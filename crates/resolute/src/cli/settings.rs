use crate::config::edit::{self, Setting};
use crate::storage::Layout;

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Canceled(String),
    Saved(String),
}

impl Outcome {
    fn cancel(reason: impl Into<String>) -> Outcome {
        Outcome::Canceled(reason.into())
    }
}

pub trait Ask {
    fn answer_needs(&mut self, _level: crate::daemon::levels::Level) {}
    fn choice(&mut self, title: &str, options: &[String]) -> std::io::Result<Option<usize>>;
    fn line(
        &mut self,
        prompt: &str,
        default: Option<&str>,
        mask: bool,
    ) -> std::io::Result<Option<String>>;
    fn say(&mut self, text: &str) -> std::io::Result<()>;
    fn an_editor_reaches_the_operator(&self) -> bool {
        true
    }
    fn confirm_with_one_key(&mut self, question: &str) -> std::io::Result<Option<bool>> {
        Ok(self
            .line(question, None, false)?
            .map(|answer| crate::cli::ui::screen::answered_yes(&answer)))
    }
}

pub struct TerminalAsk {
    interactive: bool,
}

impl Default for TerminalAsk {
    fn default() -> TerminalAsk {
        TerminalAsk::new()
    }
}

impl TerminalAsk {
    pub fn new() -> TerminalAsk {
        let interactive = unsafe { libc::isatty(libc::STDIN_FILENO) } == 1;
        TerminalAsk { interactive }
    }

    fn read_line(&self) -> std::io::Result<Option<String>> {
        use std::io::BufRead;
        let mut buffer = String::new();
        let read = std::io::stdin().lock().read_line(&mut buffer)?;
        if read == 0 {
            return Ok(None);
        }
        Ok(Some(buffer.trim_end_matches(['\r', '\n']).to_string()))
    }
}

impl Ask for TerminalAsk {
    fn choice(&mut self, title: &str, options: &[String]) -> std::io::Result<Option<usize>> {
        if !self.interactive {
            return Ok(None);
        }
        use std::io::Write;
        println!("\n{title}");
        for (n, option) in options.iter().enumerate() {
            println!("  {}. {option}", n + 1);
        }
        print!("Choose 1-{} (anything else cancels): ", options.len());
        std::io::stdout().flush()?;
        let Some(answer) = self.read_line()? else {
            return Ok(None);
        };
        Ok(answer
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|n| *n >= 1 && *n <= options.len())
            .map(|n| n - 1))
    }

    fn line(
        &mut self,
        prompt: &str,
        default: Option<&str>,
        mask: bool,
    ) -> std::io::Result<Option<String>> {
        if !self.interactive {
            return Ok(None);
        }
        if mask {
            println!(
                "A masked entry needs the in-session drawer. Run this from a \
                 session instead."
            );
            return Ok(None);
        }
        use std::io::Write;
        match default {
            Some(value) => print!("{prompt} [{value}]: "),
            None => print!("{prompt}: "),
        }
        std::io::stdout().flush()?;
        let Some(answer) = self.read_line()? else {
            return Ok(None);
        };
        if answer.trim().is_empty() {
            return Ok(default.map(str::to_string));
        }
        Ok(Some(answer))
    }

    fn say(&mut self, text: &str) -> std::io::Result<()> {
        println!("{text}");
        Ok(())
    }
}

pub fn model_config(ask: &mut dyn Ask, layout: &Layout) -> std::io::Result<Outcome> {
    let config = crate::config::load_for_the_daemon(layout.root()).ok();
    let catalog = crate::cli::providers::every_provider(config.as_ref());
    let options = crate::cli::providers::menu_lines(&catalog);

    let Some(index) = ask.choice("Configure a model provider", &options)? else {
        return Ok(Outcome::cancel("No changes made."));
    };
    let mut provider = catalog[index].clone();
    let new_own = provider.key == crate::cli::providers::OWN_PROVIDER_KEY;
    if new_own {
        provider = match your_own_provider(ask, config.as_ref())? {
            Ok(yours) => yours,
            Err(outcome) => return Ok(outcome),
        };
    }
    let provider = &provider;

    let Some(base_url) = ask.line("Endpoint", Some(provider.base_url.as_str()).filter(|url| !url.is_empty()), false)? else {
        return Ok(Outcome::cancel("No changes made."));
    };
    if base_url.trim().is_empty() {
        return Ok(Outcome::cancel(
            "An endpoint is required. Nothing was written.".to_string(),
        ));
    }
    if let Err(why) = crate::cli::providers::an_endpoint_this_build_can_call(&base_url) {
        return Ok(Outcome::cancel(format!("{why}. Nothing was written.")));
    }
    let base_url = base_url.trim().to_string();

    let secrets_file = layout.secrets();
    let mut key: Option<String> = None;
    let wants_a_key = provider.needs_key
        && !(provider.own && ask.confirm_with_one_key("Does it take an API key? (y/n)")? != Some(true));
    if wants_a_key {
        if let Some(host) = crate::cli::providers::the_key_travels_in_clear_text_to(&base_url) {
            ask.say(&format!("note: {host} is reached over plain http, so the API key travels to it in clear text and anyone on the way can read it. Use an https:// endpoint, unless {host} is yours on a network you trust."))?;
        }
        ask.say(&format!("API key from {}", provider.label))?;
        ask.say(&format!(
            "The key is written to {} (mode 600). Resolute never puts it in what it sends a model, and redacts it from what a tool hands back; on a host that gives tools no namespace of their own, a tool can still read that file.",
            secrets_file.display()
        ))?;
        match ask.line("API key", None, true)? {
            Some(entered) => {
                let named = format!("providers.{}.api_key", provider.key);
                if let Err(refusal) =
                    crate::daemon::settings_input::operator_value_refusal(&named, &entered, true)
                {
                    return Ok(Outcome::cancel(refusal.message().to_string()));
                }
                key = Some(entered);
            }
            None => return Ok(Outcome::cancel("No changes made.")),
        }
    }

    let _provider_guard = match crate::cli::providers::own_provider_lock(layout) {
        Ok(guard) => guard,
        Err(why) => return Ok(Outcome::cancel(why)),
    };
    if new_own && let Err(why) = crate::cli::providers::new_provider_in(layout, &provider.label) { return Ok(Outcome::cancel(why)); }
    let config_file = layout.config();
    let table = format!("providers.{}", provider.key);

    edit::set(
        &config_file,
        &format!("{table}.base_url"),
        Setting::Str(base_url.clone()),
    )
    .map_err(to_io)?;
    edit::set(
        &config_file,
        &format!("{table}.adapter"),
        Setting::Str(provider.adapter.as_str().to_string()),
    )
    .map_err(to_io)?;
    if provider.own {
        edit::set(&config_file, &format!("{table}.label"), Setting::Str(provider.label.clone())).map_err(to_io)?;
    }

    let key_for_lookup = key.clone();
    let kept_a_key = config.as_ref().and_then(|held| held.get(&format!("{table}.api_key"))).is_some();
    if key.is_none() && kept_a_key {
        edit::unset(&config_file, &format!("{table}.api_key")).map_err(to_io)?;
    }
    if let Some(key) = key {
        edit::set_secret(
            &config_file,
            &secrets_file,
            &format!("{table}.api_key"),
            &format!("{}.api_key", provider.key),
            &key,
        )
        .map_err(to_io)?;
    }

    let mut summary = format!(
        "{} configured.\n  endpoint: {base_url}\n  adapter:  {}\n  config:   [{table}] in {}",
        provider.label,
        provider.adapter.as_str(),
        config_file.display()
    );
    if key_for_lookup.is_some() {
        summary.push_str(&format!("\n  key:      {}", secrets_file.display()));
    } else if kept_a_key {
        summary.push_str("\n  key:      none; the key it had before is no longer sent to it");
    }

    let prompt = "Model id to add now (blank to skip)";
    if let Some(model_id) = ask.line(prompt, None, false)?
        && !model_id.trim().is_empty()
    {
        match add_model(
            layout,
            provider,
            model_id.trim(),
            &base_url,
            key_for_lookup.as_deref(),
        ) {
            Ok(note) => summary.push_str(&format!("\n\n{note}")),
            Err(err) => summary.push_str(&format!(
                "\n\nThe provider was saved. The model was not: {err}"
            )),
        }
    }

    Ok(Outcome::Saved(summary))
}

const YOUR_OWN_ADAPTERS: [crate::gateway::AdapterId; 4] = [
    crate::gateway::AdapterId::OpenAiCompat,
    crate::gateway::AdapterId::AnthropicNative,
    crate::gateway::AdapterId::GoogleGemini,
    crate::gateway::AdapterId::LlamaCpp,
];

fn the_way_it_speaks(adapter: crate::gateway::AdapterId) -> &'static str {
    match adapter {
        crate::gateway::AdapterId::OpenAiCompat => "OpenAI-compatible (most providers)",
        crate::gateway::AdapterId::AnthropicNative => "Anthropic's API",
        crate::gateway::AdapterId::GoogleGemini => "Google Gemini's API",
        crate::gateway::AdapterId::LlamaCpp => "a llama.cpp server",
    }
}

fn your_own_provider(ask: &mut dyn Ask, config: Option<&crate::config::Config>) -> std::io::Result<Result<crate::cli::providers::Listed, Outcome>> {
    let Some(named) = ask.line("A name for it, as the list will show it", None, false)? else {
        return Ok(Err(Outcome::cancel("No changes made.")));
    };
    let key = match crate::cli::providers::a_new_name_for_your_own(&named, config) {
        Ok(key) => key,
        Err(why) => return Ok(Err(Outcome::cancel(format!("{why}. Nothing was written.")))),
    };
    let ways: Vec<String> = YOUR_OWN_ADAPTERS.iter().map(|adapter| the_way_it_speaks(*adapter).to_string()).collect();
    let Some(way) = ask.choice("How does it take requests?", &ways)? else {
        return Ok(Err(Outcome::cancel("No changes made.")));
    };
    Ok(Ok(crate::cli::providers::Listed {
        key,
        label: named.trim().to_string(),
        adapter: YOUR_OWN_ADAPTERS[way],
        base_url: String::new(),
        needs_key: true,
        own: true,
    }))
}

fn add_model(
    layout: &Layout,
    provider: &crate::cli::providers::Listed,
    id: &str,
    base_url: &str,
    api_key: Option<&str>,
) -> Result<String, String> {
    use crate::gateway::manifest::{Fallback, Manifest, Sampling};

    let models_root = layout.models();
    if crate::gateway::store::dir_for(&models_root, id)?
        .join("manifest.toml")
        .is_file()
    {
        return Err(format!("`{id}` is already configured."));
    }

    let (overrides, _) = crate::gateway::registry::Overrides::load(layout);
    let (assignment, _) = crate::gateway::registry::resolve(id, &overrides);
    let license_class = crate::gateway::registry::stated_license_class(id, &overrides)
        .unwrap_or_else(|| crate::gateway::registry::class_for_provider(&provider.key));

    let fetched = crate::gateway::catalog::fetch(base_url, api_key, CATALOG_TIMEOUT);
    let unlisted_because = match &fetched {
        Ok(_) => "The provider did not list this model".to_string(),
        Err(why) => format!("The provider's model list could not be read ({why})"),
    };
    let listed = fetched
        .ok()
        .and_then(|entries| entries.into_iter().find(|e| e.id == id));
    let window = listed
        .as_ref()
        .and_then(|e| e.context_length)
        .unwrap_or(PLACEHOLDER_WINDOW);
    let name = listed
        .as_ref()
        .and_then(|e| e.name.clone())
        .unwrap_or_else(|| id.rsplit('/').next().unwrap_or(id).to_string());

    let manifest = Manifest {
        id: id.to_string(),
        name,
        description: None,
        backend: provider.adapter.as_str().to_string(),
        license_class: license_class.as_str().to_string(),
        added_at: Some(crate::cli::settings::today()),
        added_by: None,
        config_key: provider.key.clone(),
        sampling: Sampling {
            temperature: None,
            max_tokens: None,
            top_p: None,
        },
        window,
        oversized_threshold: None,
        ingestion_stub_bytes: None,
        pruning_threshold: None,
        compaction_threshold: None,
        tool_calls: None,
        vision: None,
        instruction_tier: assignment.instruction_tier,
        fallback: Fallback::default(),
        unknown_fields: Vec::new(),
    };
    let path = crate::gateway::store::write(&models_root, &manifest)?;
    let window_note = if listed.as_ref().and_then(|e| e.context_length).is_some() {
        format!("{window} tokens, read from the provider")
    } else {
        format!(
            "{window} tokens - a PLACEHOLDER. {unlisted_because}, so set the real window \
             with `resolute models edit {id} --window <tokens>`; the context bar measures \
             against it."
        )
    };
    Ok(format!(
        "Model `{id}` added ({}).\n  context window: {window_note}",
        path.display()
    ))
}

pub fn today() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

const PLACEHOLDER_WINDOW: u32 = 128_000;

const CATALOG_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

pub enum Confining {
    Chosen(crate::plugin::install::Confinement),
    Canceled(String),
}

pub const INSTALL_IT_UNCONFINED: &str = "Confined installation is not possible on this machine. \
     `resolute plugins install <path> --unconfined` installs it anyway, with full access to \
     your machine and nothing limiting it.";

pub fn confinement_stated_or_asked(
    ask: &mut dyn Ask,
    name: &str,
    dir: &std::path::Path,
    provenance: crate::contribution::Provenance,
    stated: Option<crate::plugin::install::Confinement>,
    available: bool,
) -> std::io::Result<Confining> {
    let Some(stated) = stated else {
        return confinement_choice(ask, name, dir, provenance, available);
    };
    say_what_it_declared(ask, name, dir, provenance)?;
    if stated == crate::plugin::install::Confinement::Confined
        && !available
        && let Some(reason) = crate::plugin::install::confinement_unavailable_reason()
    {
        ask.say(&reason)?;
        return Ok(Confining::Canceled(
            crate::plugin::install::CONFINEMENT_UNAVAILABLE_HERE.to_string(),
        ));
    }
    if stated == crate::plugin::install::Confinement::Unconfined {
        ask.say(&format!(
            "`{name}` will run with full access to your machine. Freedom LLM \
             cannot limit what it does."
        ))?;
    }
    Ok(Confining::Chosen(stated))
}

fn say_what_it_declared(
    ask: &mut dyn Ask,
    name: &str,
    dir: &std::path::Path,
    provenance: crate::contribution::Provenance,
) -> std::io::Result<()> {
    let manifest = dir.join(crate::contribution::FILE);
    let declared = match std::fs::read_to_string(&manifest) {
        Ok(text) => match text.parse::<toml_edit::DocumentMut>() {
            Ok(_) => crate::contribution::approval::Reach::from_manifest(&text),
            Err(err) => {
                return ask.say(&format!(
                    "`{name}` carries {} and it is not valid TOML ({}), so what it declares \
                     about what it reaches is not known. Nothing below is a statement that it \
                     reaches nothing.",
                    manifest.display(),
                    err.to_string().lines().next().unwrap_or_default()
                ));
            }
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            crate::contribution::approval::Reach::default()
        }
        Err(err) => {
            return ask.say(&format!(
                "`{name}` carries {} and it could not be read ({err}), so what it declares \
                 about what it reaches is not known. Nothing below is a statement that it \
                 reaches nothing.",
                manifest.display()
            ));
        }
    };
    if let Some(notice) = crate::contribution::declaration_notice(
        crate::contribution::Kind::Plugin,
        name,
        provenance,
        &declared,
    ) {
        for line in notice.lines() {
            ask.say(line)?;
        }
    }
    Ok(())
}

pub fn confinement_choice(
    ask: &mut dyn Ask,
    name: &str,
    dir: &std::path::Path,
    provenance: crate::contribution::Provenance,
    available: bool,
) -> std::io::Result<Confining> {
    use crate::plugin::install as pi;

    say_what_it_declared(ask, name, dir, provenance)?;
    if let Some(reason) = pi::confinement_unavailable_reason().filter(|_| !available) {
        ask.say("")?;
        ask.say(&reason)?;
    }

    let Some(choice) = ask.choice(
        &format!("Install `{name}`"),
        &pi::install_choices(available),
    )?
    else {
        let unanswered = "Not installed: no install choice was made. If this ran without a terminal, there was nobody to ask; run it in a terminal to choose how to install it.";
        return Ok(Confining::Canceled(match available {
            true => unanswered.to_string(),
            false => format!("{unanswered} {INSTALL_IT_UNCONFINED}"),
        }));
    };

    let confinement = match choice {
        0 if !available => {
            return Ok(Confining::Canceled(INSTALL_IT_UNCONFINED.to_string()));
        }
        0 => pi::Confinement::Confined,
        1 => pi::Confinement::Unconfined,
        _ => return Ok(Confining::Canceled("Not installed.".to_string())),
    };

    if confinement == pi::Confinement::Unconfined {
        ask.say("")?;
        ask.say(&format!(
            "`{name}` will run with full access to your machine. Freedom LLM \
             cannot limit what it does."
        ))?;
        ask.say(crate::sandbox::catastrophic::CONFIRM_INSTRUCTION)?;
        match ask.line("Confirm", None, false)? {
            Some(typed) if crate::sandbox::catastrophic::type_back_accepted(&typed) => {}
            _ => {
                return Ok(Confining::Canceled(
                    "Not confirmed. Not installed.".to_string(),
                ));
            }
        }
    }
    Ok(Confining::Chosen(confinement))
}

pub fn record_confinement(
    layout: &Layout,
    name: &str,
    confinement: crate::plugin::install::Confinement,
) -> std::io::Result<std::path::PathBuf> {
    let config_file = layout.config();
    let key = crate::plugin::install::confinement_key(name);
    edit::set(&config_file, &key, Setting::Str(confinement.as_str().to_string())).map_err(to_io)?;
    crate::security::trust_log::tell_whoever_acted_if_unkept(crate::security::trust_log::note_a_setting(
        layout,
        &key,
        &format!("was set to `{}` when the plugin was installed", confinement.as_str()),
    ));
    Ok(config_file)
}

pub fn plugin_config(ask: &mut dyn Ask, layout: &Layout, cwd: &std::path::Path) -> std::io::Result<Outcome> {
    use crate::plugin::install as pi;

    let cfg = crate::config::load_for_cwd(cwd).ok();
    let found = match pi::discover_or_refuse(layout, cfg.as_ref(), env!("CARGO_PKG_VERSION")) {
        Ok(found) => found,
        Err(why) => return Ok(Outcome::cancel(why)),
    };
    if found.is_empty() {
        return Ok(Outcome::cancel(format!(
            "No plugins installed. They live in {}.",
            layout.plugins().display()
        )));
    }

    let options: Vec<String> = found.iter().map(pi::status_line_with_state).collect();
    let Some(index) = ask.choice("Installed plugins", &options)? else {
        return Ok(Outcome::cancel("No changes made."));
    };
    let plugin = &found[index];
    let name = plugin.name();

    let available = pi::confinement_available();
    if let Some(reason) = pi::confinement_unavailable_reason() {
        ask.say(&reason)?;
    }
    let states = vec![
        if available {
            "confined    - only its declared permissions".to_string()
        } else {
            "confined    - UNAVAILABLE on this machine".to_string()
        },
        "unconfined  - full access to your machine".to_string(),
    ];
    let Some(choice) = ask.choice(&format!("{name} - run it"), &states)? else {
        return Ok(Outcome::cancel("No changes made."));
    };
    if choice == 0 && !available {
        return Ok(Outcome::cancel(format!(
            "{} No changes made. `resolute doctor` names what this host is missing.",
            pi::confinement_unavailable_reason().unwrap_or_else(|| {
                "Confinement cannot be enforced on this machine.".to_string()
            })
        )));
    }
    let chosen = if choice == 0 {
        pi::Confinement::Confined
    } else {
        pi::Confinement::Unconfined
    };

    if chosen == pi::Confinement::Unconfined {
        ask.say(crate::sandbox::catastrophic::CONFIRM_INSTRUCTION)?;
        match ask.line("Confirm", None, false)? {
            Some(typed) if crate::sandbox::catastrophic::type_back_accepted(&typed) => {}
            _ => return Ok(Outcome::cancel("Not confirmed. No changes made.")),
        }
    }

    let config_file = layout.config();
    let key = pi::confinement_key(&name);
    edit::set(&config_file, &key, Setting::Str(chosen.as_str().to_string())).map_err(to_io)?;
    crate::security::trust_log::tell_whoever_acted_if_unkept(crate::security::trust_log::note_a_setting(layout, &key, &format!("was set to `{}`", chosen.as_str())));
    Ok(Outcome::Saved(format!(
        "`{name}` now runs {}.",
        chosen.as_str()
    )))
}

pub fn plugin_report(layout: &Layout) -> String {
    use crate::plugin::install as pi;
    let cfg = std::env::current_dir()
        .ok()
        .and_then(|cwd| crate::config::load_for_cwd(&cwd).ok());
    let found = match pi::discover_or_refuse(layout, cfg.as_ref(), env!("CARGO_PKG_VERSION")) {
        Ok(found) => found,
        Err(why) => return format!("{why}\n{}", never_prompting_section(cfg.as_ref())),
    };
    let mut out = if found.is_empty() {
        format!(
            "No plugins installed. They live in {}.\n",
            layout.plugins().display()
        )
    } else {
        let mut installed = String::from("Installed plugins\n");
        for plugin in &found {
            installed.push_str(&pi::status_line_with_state(plugin));
            installed.push('\n');
        }
        installed
    };
    out.push_str(&never_prompting_section(cfg.as_ref()));
    if !found.is_empty() {
        out.push_str("\nChange how one runs with `/plugin-config`.\n");
    }
    out
}

fn never_prompting_section(cfg: Option<&crate::config::Config>) -> String {
    let Some(cfg) = cfg else {
        return "\nThe config could not be read, so which servers are set never to prompt is \
                not known here. `resolute config show` reports what is wrong with it.\n"
            .to_string();
    };
    let never = crate::mcp::stdio::Registry::never_prompting_in_config(cfg);
    if never.is_empty() {
        return String::new();
    }
    format!(
        "\nMCP servers configured NEVER to prompt (`trust_level = \"trusted\"`):\n  {}\n\
         Their tools run without asking you. Change it with `mcp.servers.<name>.trust_level`.\n",
        never.join(", ")
    )
}

fn the_configuration_here() -> Result<crate::config::Config, String> {
    let cwd = std::env::current_dir()
        .map_err(|err| format!("the current directory could not be read ({err})"))?;
    crate::config::load_for_cwd(&cwd).map_err(|err| err.to_string())
}

fn postures_not_read(why: &str) -> String {
    format!(
        "The configuration could not be read ({}), so the postures below are the built-in \
         defaults and not what your config.toml sets. `resolute config show` reports what \
         is wrong with it.",
        why.trim()
    )
}

pub fn rebel_config(ask: &mut dyn Ask, layout: &Layout, cwd: &std::path::Path) -> std::io::Result<Outcome> {
    rebel_config_with(ask, layout, crate::config::load_for_cwd(cwd).map_err(|err| err.to_string()))
}

fn rebel_config_with(
    ask: &mut dyn Ask,
    layout: &Layout,
    loaded: Result<crate::config::Config, String>,
) -> std::io::Result<Outcome> {
    use crate::sandbox::catastrophic as cat;

    if let Err(why) = &loaded {
        return Ok(Outcome::cancel(format!(
            "{} Nothing was changed: a posture chosen here would be written into a file \
             that cannot be read.",
            postures_not_read(why)
        )));
    }
    let cfg = loaded.ok();
    let patterns = cat::hard_blocked_names();

    let options: Vec<String> = patterns
        .iter()
        .map(|pattern| {
            let posture = posture_in_force(cfg.as_ref(), pattern);
            let note = what_undoing_it_takes(pattern);
            format!("{pattern:<24} {:<8} {note}", posture.as_str())
        })
        .collect();

    let Some(index) = ask.choice("Rebel Mode - what it may override", &options)? else {
        return Ok(Outcome::cancel("No changes made."));
    };
    let pattern = patterns[index];

    ask.say(cat::consequence(pattern))?;
    let password_kept = crate::daemon::settings::a_saved_allow_still_asks_for_the_password(pattern);
    let offered: Vec<cat::Posture> = cat::Posture::ALL.iter().copied().filter(|posture| !(password_kept && *posture == cat::Posture::Allow)).collect();
    let states: Vec<String> = offered
        .iter()
        .map(|p| {
            let meaning = match (p, password_kept) {
                (cat::Posture::Blocked, _) => "refused, even in Rebel Mode",
                (cat::Posture::Confirm, true) => "Rebel allows it after you give your user password, each time",
                (cat::Posture::Confirm, false) => "Rebel allows it, but you confirm each time",
                (cat::Posture::Allow, _) => "Rebel allows it silently",
            };
            format!("{:<8} {meaning}", p.as_str())
        })
        .collect();
    if password_kept {
        ask.say("No setting lets Rebel Mode run this without your user password, so `allow` is not offered.")?;
    }

    let Some(choice) = ask.choice(&format!("{pattern} - set to"), &states)? else {
        return Ok(Outcome::cancel("No changes made."));
    };
    let chosen = offered[choice];

    let config_file = layout.config();
    let key = cat::posture_key(pattern);
    edit::set(&config_file, &key, Setting::Str(chosen.as_str().to_string())).map_err(to_io)?;
    crate::security::trust_log::tell_whoever_acted_if_unkept(crate::security::trust_log::note_a_setting(layout, &key, &format!("was set to `{}`", chosen.as_str())));

    Ok(Outcome::Saved(format!(
        "{pattern} is now `{}`.\n  config: [rebel.overrides] in {}",
        chosen.as_str(),
        config_file.display()
    )))
}

fn posture_in_force(cfg: Option<&crate::config::Config>, pattern: &str) -> crate::sandbox::catastrophic::Posture {
    match crate::sandbox::catastrophic::configured_posture(cfg, pattern) {
        crate::sandbox::catastrophic::Posture::Allow if crate::daemon::settings::a_saved_allow_still_asks_for_the_password(pattern) => crate::sandbox::catastrophic::Posture::Confirm,
        posture => posture,
    }
}

const REBEL_NOTES: &[(&str, &str)] = &[
    (
        "layer 1: allowlist",
        "no command is pre-approved or pre-denied",
    ),
    (
        "layer 2: catastrophic detector",
        "reversible patterns run unasked; the seven below still apply",
    ),
    (
        "layer 3: structural write detection",
        "writes are not detected from the command text",
    ),
    (
        "layer 4: structural read detection",
        "reads outside the project are not put to you",
    ),
    (
        "layer 5: model classifier",
        "no second opinion is asked for",
    ),
    (
        "layer 6: default write",
        "an unclassified call is not treated as a write",
    ),
    ("per-turn tool budget", "unlimited"),
    (
        "permission prompts for write-class and neutral-class tools",
        "nothing is put to you, except what is always asked: the destructive actions that need your user password, the agent's identity, high-security devices, a filter waiver, a managed install, a server you set to ask each time, and a hook that answers ask",
    ),
    (
        "the event log",
        "every tool call and result is flagged rebel_mode_bypass",
    ),
    (
        "secret redaction",
        "configured and detected secrets are still masked",
    ),
    (
        "the protected list",
        "SSH and GPG keys, credentials, browser profiles, Resolute's own data and the managed tools folder stay refused, and so does any folder holding them",
    ),
    (
        "folders outside the project",
        "the folder a command needs opens for that call only, the log names it, and nothing is saved; a folder too large or unreadable to check is refused, as outside Rebel, and the refusal names it",
    ),
];

pub fn rebel_posture_report() -> String {
    rebel_posture_report_for(the_configuration_here())
}

fn what_undoing_it_takes(pattern: &str) -> &'static str {
    use crate::sandbox::catastrophic as cat;
    match pattern {
        "Recursive delete root" => "not reversible if deleted",
        "Recursive delete home" => "not reversible if deleted; always asks your password",
        _ if cat::reversible(pattern) => "reversible",
        _ => "NOT reversible",
    }
}

fn rebel_posture_report_for(loaded: Result<crate::config::Config, String>) -> String {
    use crate::sandbox::catastrophic as cat;
    use crate::sandbox::rebel;
    let (cfg, not_read) = match loaded {
        Ok(cfg) => (Some(cfg), None),
        Err(why) => (None, Some(postures_not_read(&why))),
    };

    let mut out = String::from("Rebel Mode - what happens to each layer\n");
    let width = rebel::SUSPENDED
        .iter()
        .chain(rebel::NEVER_SUSPENDED)
        .map(|s| s.chars().count())
        .max()
        .unwrap_or(0)
        + 2;
    for subsystem in rebel::SUSPENDED.iter().chain(rebel::NEVER_SUSPENDED) {
        let status = if rebel::survives_rebel(subsystem) {
            "STILL ON"
        } else {
            "suspended"
        };
        let note = REBEL_NOTES
            .iter()
            .find(|(name, _)| name == subsystem)
            .map(|(_, note)| *note)
            .unwrap_or_default();
        out.push_str(&format!("  {subsystem:<width$}{status}\n"));
        if !note.is_empty() {
            out.push_str(&format!("      {note}\n"));
        }
    }

    out.push_str("\nOn an unconfined machine (sandbox off, or neither namespaces nor Landlock ABI 3), Bash skips approval only when its complete reach is readable and contains no protected data, including the active data root and its shares. A lifted command reads and writes only inside the project or a granted folder; anything else it reads or writes is asked, with the reason shown. A lifted command never runs through a login shell. Hardlinked regular operands, background calls and hidden utility writes also require review. Variables, scripts, interpreters, build hooks and other unknown reach require the operator to review the ordinary permission question. Confined machines keep their existing Rebel behavior.\n");
    out.push_str("\nRebel Mode - what it may override, per catastrophic pattern\n");
    if let Some(said) = &not_read {
        out.push_str(&format!("  {said}\n"));
    }
    for pattern in cat::hard_blocked_names() {
        let posture = posture_in_force(cfg.as_ref(), pattern);
        let note = what_undoing_it_takes(pattern);
        out.push_str(&format!("  {pattern:<24} {:<8} {note}\n", posture.as_str()));
    }
    out.push_str("\nChange these with `/rebel-config`.\n");
    out
}

pub fn web_config(ask: &mut dyn Ask, layout: &Layout) -> std::io::Result<Outcome> {
    let catalog = crate::tools::web::PROVIDERS;
    let mut options: Vec<String> = catalog
        .iter()
        .map(|p| format!("{:<24} {}", p.label, p.cost))
        .collect();
    options.push(format!("{:<24} {}", "None", "turn web search off"));

    let Some(index) = ask.choice("Configure web search", &options)? else {
        return Ok(Outcome::cancel("No changes made."));
    };

    let config_file = layout.config();
    let secrets_file = layout.secrets();

    if index == catalog.len() {
        edit::set(
            &config_file,
            "web.search.provider",
            Setting::Str("off".into()),
        )
        .map_err(to_io)?;
        return Ok(Outcome::Saved(
            "Web search turned off for the sessions you start from now on. Restrictions on network \
             destinations apply before this session's next action."
                .to_string(),
        ));
    }

    let provider = &catalog[index];

    let mut base_url: Option<String> = None;
    if provider.needs_base_url {
        ask.say("This provider runs on your own machine - give its address.")?;
        match ask.line("Instance URL", Some("http://localhost:8888"), false)? {
            Some(url) => base_url = Some(url),
            None => return Ok(Outcome::cancel("No changes made.")),
        }
    }

    let mut key: Option<String> = None;
    if provider.needs_key {
        ask.say(&format!("{} - {}", provider.label, provider.cost))?;
        ask.say(&format!("Key from {}", provider.label))?;
        match ask.line("API key", None, true)? {
            Some(entered) => {
                if let Err(refusal) =
                    crate::daemon::settings_input::operator_value_refusal("web.search.api_key", &entered, true)
                {
                    return Ok(Outcome::cancel(refusal.message().to_string()));
                }
                key = Some(entered);
            }
            None => return Ok(Outcome::cancel("No changes made.")),
        }
    }

    edit::set(
        &config_file,
        "web.search.provider",
        Setting::Str(provider.id.to_string()),
    )
    .map_err(to_io)?;

    match base_url {
        Some(url) => {
            edit::set(&config_file, "web.search.base_url", Setting::Str(url)).map_err(to_io)?
        }
        None => edit::unset(&config_file, "web.search.base_url").map_err(to_io)?,
    }

    match key {
        Some(key) => edit::set_secret(
            &config_file,
            &secrets_file,
            "web.search.api_key",
            "web.api_key",
            &key,
        )
        .map_err(to_io)?,
        None => edit::unset(&config_file, "web.search.api_key").map_err(to_io)?,
    }

    Ok(Outcome::Saved(format!(
        "Web search: {}, for the sessions you start from now on. Restrictions on network \
         destinations apply before this session's next action.",
        provider.label
    )))
}

fn to_io(err: edit::EditError) -> std::io::Error {
    std::io::Error::other(err.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_model_wizard_uses_provider_class_unless_a_class_is_stated() {
        for (provider, stated, expected) in [
            ("ollama", false, "own"),
            ("openrouter", false, "proprietary"),
            ("ollama", true, "restricted"),
        ] {
            let home = Home::new(&format!("model-wizard-{provider}-{stated}"));
            let layout = home.layout();
            std::fs::write(layout.license_overrides(), if stated {
                "[[model]]\nid = \"local/wizard\"\nlicense_class = \"restricted\"\n"
            } else {
                "[[model]]\nid = \"local/wizard\"\ninstruction_tier = \"high\"\n"
            }).unwrap();
            let provider = crate::cli::providers::find_listed(None, provider).unwrap();
            super::add_model(&layout, &provider, "local/wizard", "http://127.0.0.1:9/v1", None).unwrap();
            let models = crate::gateway::store::scan(&layout.models()).0;
            assert_eq!(models[0].manifest.license_class, expected);
        }
    }

    #[test]
    fn a_terminal_ask_with_no_tty_answers_nothing() {
        let mut ask = super::TerminalAsk { interactive: false };
        use super::Ask;
        assert_eq!(
            ask.choice("Install `x`", &["confined".into(), "unconfined".into()])
                .unwrap(),
            None,
            "a choice was made for an operator who is not there"
        );
        assert_eq!(
            ask.line("Confirm", None, false).unwrap(),
            None,
            "a line was answered for an operator who is not there"
        );
        ask.say("the third-party warning").unwrap();
    }

    #[test]
    fn a_plugin_does_not_install_without_an_operator_to_consent() {
        let dir = crate::storage::scratch::root().join(format!(
            "settings-consent-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = crate::storage::Layout::at(&dir);

        let mut ask = super::TerminalAsk { interactive: false };
        let outcome = super::confinement_choice(
            &mut ask,
            "ledger",
            &layout.plugins().join("ledger"),
            crate::contribution::Provenance::of(None, crate::contribution::Came::Elsewhere),
            crate::plugin::install::confinement_available(),
        )
        .unwrap();
        assert!(
            matches!(outcome, super::Confining::Canceled(_)),
            "a plugin was consented to with nobody at the terminal"
        );
        if let super::Confining::Canceled(said) = &outcome {
            assert!(said.contains("no install choice was made") && said.contains("run it in a terminal to choose"), "a refusal with nobody at the terminal does not say to run it in one: {said}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    #[test]
    fn a_plugins_directory_that_does_not_read_is_not_reported_as_no_plugins() {
        let dir = crate::storage::scratch::root().join(format!(
            "settings-plugins-unread-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let empty = plugin_report(&layout);
        std::fs::write(layout.plugins(), "a file where the plugins directory goes").unwrap();
        let unread = plugin_report(&layout);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(empty.contains("No plugins installed"), "the control: {empty}");
        assert!(
            !unread.contains("No plugins installed") && unread.contains("cannot be read"),
            "a plugins directory that could not be read was reported as holding none: {unread}"
        );
    }

    struct Script {
        choices: Vec<Option<usize>>,
        lines: Vec<Option<String>>,
        pub said: Vec<String>,
        offered: Vec<String>,
    }

    impl Script {
        fn new(choices: Vec<Option<usize>>, lines: Vec<Option<&str>>) -> Script {
            Script {
                choices,
                lines: lines.into_iter().map(|l| l.map(str::to_string)).collect(),
                said: Vec::new(),
                offered: Vec::new(),
            }
        }
    }

    impl Ask for Script {
        fn choice(&mut self, _: &str, options: &[String]) -> std::io::Result<Option<usize>> {
            self.offered.extend(options.iter().cloned());
            Ok(if self.choices.is_empty() {
                None
            } else {
                self.choices.remove(0)
            })
        }
        fn line(
            &mut self,
            _: &str,
            default: Option<&str>,
            _: bool,
        ) -> std::io::Result<Option<String>> {
            if self.lines.is_empty() {
                return Ok(None);
            }
            Ok(self.lines.remove(0).or_else(|| default.map(str::to_string)))
        }
        fn say(&mut self, text: &str) -> std::io::Result<()> {
            self.said.push(text.to_string());
            Ok(())
        }
    }

    fn numbered_by_itself(option: &str) -> bool {
        let digits = option.trim_start().chars().take_while(char::is_ascii_digit).count();
        digits > 0 && option.trim_start()[digits..].starts_with('.')
    }

    #[test]
    fn a_chooser_is_not_handed_options_that_carry_their_own_numbers() {
        assert!(numbered_by_itself(" 1. OpenRouter"), "the check cannot see a numbered option");
        assert!(!numbered_by_itself("OpenRouter"), "the check sees a number that is not there");
        let home = Home::new("chooser-unnumbered");
        for (menu, run) in [
            ("model", model_config as fn(&mut dyn Ask, &Layout) -> std::io::Result<Outcome>),
            ("web", web_config),
        ] {
            let mut ask = Script::new(vec![None], vec![]);
            run(&mut ask, &home.layout()).unwrap();
            assert!(!ask.offered.is_empty(), "the {menu} menu offered nothing, so nothing is measured");
            let numbered: Vec<&String> = ask.offered.iter().filter(|option| numbered_by_itself(option)).collect();
            assert!(numbered.is_empty(), "the {menu} menu numbers options the chooser numbers again: {numbered:?}");
        }
    }

    #[test]
    fn a_confirmation_typed_as_a_word_is_read_as_the_word_says() {
        for (said, meant) in [("yes", Some(true)), ("y", Some(true)), ("no", Some(false))] {
            let mut ask = Script::new(vec![], vec![Some(said)]);
            assert_eq!(ask.confirm_with_one_key("Delete it? Y/N").unwrap(), meant, "`{said}` was misread");
        }
    }

    #[test]
    fn a_declaration_that_cannot_be_read_is_not_said_to_declare_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let home = Home::new("undeclared-unreadable");
        let dir = home.layout().root().join("pkg");
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = dir.join(crate::contribution::FILE);
        std::fs::write(&manifest, "[permissions]\nnetwork = [\"api.example.com\"]\n").unwrap();
        let mut control = Script::new(vec![], vec![]);
        say_what_it_declared(&mut control, "probe", &dir, crate::contribution::Provenance::ThirdParty).unwrap();
        let shown = control.said.join("\n");
        assert!(shown.contains("api.example.com") && !shown.contains("declares nothing"), "the control failed: a readable declaration was not shown: {shown}");

        std::fs::write(&manifest, "[permissions\nnetwork = [\"api.example.com\"]\n").unwrap();
        let mut broken = Script::new(vec![], vec![]);
        say_what_it_declared(&mut broken, "probe", &dir, crate::contribution::Provenance::ThirdParty).unwrap();
        let shown = broken.said.join("\n");
        assert!(!shown.contains("declares nothing") && shown.contains("not valid TOML"), "a declaration that does not parse was shown as declaring nothing: {shown}");
        std::fs::write(&manifest, "[permissions]\nnetwork = [\"api.example.com\"]\n").unwrap();

        std::fs::set_permissions(&manifest, std::fs::Permissions::from_mode(0o000)).unwrap();
        let mut script = Script::new(vec![], vec![]);
        let said = say_what_it_declared(&mut script, "probe", &dir, crate::contribution::Provenance::ThirdParty);
        std::fs::set_permissions(&manifest, std::fs::Permissions::from_mode(0o600)).unwrap();
        said.unwrap();
        let all = script.said.join("\n");
        assert!(!all.contains("declares nothing"), "a declaration that could not be read was shown as declaring nothing: {all}");
        assert!(all.contains("could not be read") && all.contains("not known"), "{all}");
    }

    #[test]
    fn a_posture_report_over_a_configuration_it_could_not_read_says_whose_postures_it_shows() {
        let read = rebel_posture_report_for(Ok(crate::config::from_str_for_test("")));
        assert!(!read.contains("could not be read"), "the control failed: {read}");
        let unread = rebel_posture_report_for(Err("config.toml: permission denied".to_string()));
        assert!(
            unread.contains("could not be read") && unread.contains("built-in defaults"),
            "the defaults were shown as the configured postures: {unread}"
        );
        let home = Home::new("rebel-unread");
        let mut script = Script::new(vec![Some(0), Some(2)], vec![Some("yes")]);
        let chosen = rebel_config_with(&mut script, &home.layout(), Err("config.toml: permission denied".to_string())).unwrap();
        let Outcome::Canceled(why) = &chosen else {
            panic!("a posture was offered and written over a configuration that could not be read: {chosen:?}");
        };
        assert!(why.contains("could not be read"), "{why}");
        let mut control = Script::new(vec![None], vec![]);
        let asked = rebel_config_with(&mut control, &home.layout(), Ok(crate::config::from_str_for_test(""))).unwrap();
        assert_eq!(asked, Outcome::Canceled("No changes made.".to_string()), "the control failed: a readable configuration was not asked about");
    }

    #[test]
    fn a_model_the_provider_could_not_be_asked_about_is_not_said_to_be_unlisted() {
        let home = Home::new("catalog-unreached");
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        let provider = crate::cli::providers::every_provider(None)
            .into_iter()
            .find(|p| !p.needs_key)
            .expect("a local provider is listed");
        let said = add_model(&home.layout(), &provider, "vendor/unasked", &format!("http://127.0.0.1:{port}/v1"), None)
            .unwrap_or_else(|why| panic!("the control failed: {why}"));
        assert!(
            !said.contains("did not list this model") && said.contains("could not be read"),
            "a provider that could not be reached was reported as not listing the model: {said}"
        );
    }

    #[test]
    fn rebel_config_writes_the_chosen_posture_to_the_user_layer() {
        use crate::sandbox::catastrophic::Posture;
        let home = Home::new("rebel-set");
        let mut script = Script::new(vec![Some(0), Some(0)], vec![]);
        let outcome = rebel_config(&mut script, &home.layout(), &std::env::current_dir().expect("a directory")).expect("flow runs");
        assert!(matches!(outcome, Outcome::Saved(_)), "{outcome:?}");
        let written = home.read("config.toml");
        assert!(written.contains("recursive_delete_root"), "{written}");
        assert!(written.contains("blocked"), "{written}");
        assert_eq!(Posture::parse("blocked"), Some(Posture::Blocked));
    }

    #[test]
    fn a_control_changed_in_settings_is_written_to_the_daemon_log() {
        let home = Home::new("control-logged");
        let layout = home.layout();
        let plugin = layout.plugins().join("ledger");
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::write(
            plugin.join("resolute.toml"),
            "[plugin]\nname = \"ledger\"\nversion = \"1.0.0\"\n\n[command]\nexec = \"true\"\n\n[permissions]\nfilesystem = \"none\"\n",
        )
        .unwrap();
        let log = || std::fs::read_to_string(crate::daemon::log::file_this_process_writes(&layout)).unwrap_or_default();

        let mut posture = Script::new(vec![Some(0), Some(0)], vec![]);
        let posted = rebel_config(&mut posture, &layout, &std::env::current_dir().expect("a directory")).expect("flow runs");
        let after_posture = log();
        let mut confining = Script::new(vec![Some(0), Some(1)], vec![Some(crate::sandbox::catastrophic::CONFIRM_PHRASE)]);
        let confined = plugin_config(&mut confining, &layout, &std::env::current_dir().expect("a directory")).expect("flow runs");
        let after_confining = log();

        assert!(matches!(posted, Outcome::Saved(_)), "{posted:?}");
        assert!(
            after_posture.contains("`rebel.") && after_posture.contains("blocked"),
            "a Rebel posture changed in settings left no line in the daemon log: {after_posture}"
        );
        assert!(matches!(confined, Outcome::Saved(_)), "{confined:?}");
        assert!(
            after_confining.contains("`plugins.confinement.ledger`") && after_confining.contains("unconfined"),
            "a plugin set to run unconfined in settings left no line in the daemon log: {after_confining}"
        );
    }

    #[test]
    fn allow_is_offered_only_where_a_saved_allow_would_be_honored() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("Rebel posture menu fixtures", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let names = crate::sandbox::catastrophic::hard_blocked_names();
        let offered_for = |pattern: &str| {
            let home = Home::new("rebel-offered");
            let index = names.iter().position(|name| *name == pattern).expect("a hard-blocked pattern");
            let mut script = Script::new(vec![Some(index), None], vec![]);
            let _ = rebel_config(&mut script, &home.layout(), &std::env::current_dir().expect("a directory")).expect("flow runs");
            let states: Vec<String> = script.offered.split_off(names.len());
            (states, script.said)
        };
        let (recoverable, _) = offered_for("Shutdown/reboot");
        assert!(recoverable.iter().any(|state| state.starts_with("allow")), "the control failed: allow was not offered for a pattern Rebel still lets through on a saved allow: {recoverable:?}");
        for pattern in ["Mass system chmod", "Force-format", "DD to disk", "Recursive delete home"] {
            let (states, said) = offered_for(pattern);
            assert!(!states.iter().any(|state| state.starts_with("allow")), "`{pattern}`: the menu offered allow, which no longer skips the user password: {states:?}");
            assert!(states.iter().any(|state| state.starts_with("confirm") && state.contains("user password")), "`{pattern}`: confirm does not say the user password is asked each time: {states:?}");
            assert!(said.iter().any(|line| line.contains("No setting lets Rebel Mode run this without your user password")), "`{pattern}`: the menu did not say why allow is not offered: {said:?}");
        }
    }

    #[test]
    fn a_saved_allow_that_still_asks_for_the_password_is_shown_as_confirm() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("Rebel posture display fixtures", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let cfg = || crate::config::from_str_for_test("[rebel.overrides]\nforce_format = \"allow\"\nrecursive_delete_home = \"allow\"\nshutdown_reboot = \"allow\"\n");
        let report = rebel_posture_report_for(Ok(cfg()));
        let row = |pattern: &str| report.lines().find(|line| line.trim_start().starts_with(pattern)).unwrap_or_default().to_string();
        assert!(row("Shutdown/reboot").contains("allow"), "the control failed: a saved allow Rebel honors was not shown as allow:\n{report}");
        for pattern in ["Force-format", "Recursive delete home"] {
            assert!(row(pattern).contains("confirm") && !row(pattern).contains("allow"), "`{pattern}`: a saved allow that still asks for the password was shown as allow:\n{report}");
        }
        let home = Home::new("rebel-legacy-allow");
        let mut script = Script::new(vec![None], vec![]);
        let _ = rebel_config_with(&mut script, &home.layout(), Ok(cfg())).unwrap();
        let listed = |pattern: &str| script.offered.iter().find(|line| line.starts_with(pattern)).cloned().unwrap_or_default();
        assert!(listed("Shutdown/reboot").contains("allow") && listed("Force-format").contains("confirm") && !listed("Force-format").contains("allow"), "the menu listed a saved allow that still asks as allow: {:?}", script.offered);
    }

    #[test]
    fn every_rebel_row_says_truly_whether_its_damage_can_be_undone() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("Rebel posture menu fixtures", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let report = rebel_posture_report_for(Ok(crate::config::from_str_for_test("")));
        let home = Home::new("rebel-undo-labels");
        let mut script = Script::new(vec![None], vec![]);
        let _ = rebel_config_with(&mut script, &home.layout(), Ok(crate::config::from_str_for_test(""))).unwrap();
        let mut wrong = Vec::new();
        for (pattern, said) in [
            ("Recursive delete root", "not reversible if deleted"),
            ("Recursive delete home", "not reversible if deleted; always asks your password"),
            ("Force-format", "NOT reversible"),
            ("Shutdown/reboot", "reversible"),
            ("Fork bomb", "reversible"),
            ("Mass system chmod", "NOT reversible"),
        ] {
            let in_report = report.lines().find(|line| line.trim_start().starts_with(pattern)).unwrap_or_default();
            let in_menu = script.offered.iter().find(|line| line.starts_with(pattern)).cloned().unwrap_or_default();
            for (place, row) in [("report", in_report), ("menu", in_menu.as_str())] {
                if !row.trim_end().ends_with(&format!("  {said}")) { wrong.push(format!("{place}: `{pattern}` should end with `{said}`: {row:?}")); }
            }
        }
        for pattern in crate::sandbox::catastrophic::hard_blocked_names() {
            if !report.lines().any(|line| line.trim_start().starts_with(pattern)) || !script.offered.iter().any(|line| line.starts_with(pattern)) { wrong.push(format!("the control failed: `{pattern}` is not a row of both the report and the menu")); }
        }
        assert!(wrong.is_empty(), "a Rebel row says its damage can be undone when it cannot, or the other way round: {wrong:#?}");
    }

    #[test]
    fn a_reversible_pattern_needs_no_type_back() {
        let home = Home::new("rebel-reversible");
        let mut script = Script::new(vec![Some(0), Some(2)], vec![]);
        let outcome = rebel_config(&mut script, &home.layout(), &std::env::current_dir().expect("a directory")).expect("flow runs");
        assert!(matches!(outcome, Outcome::Saved(_)), "{outcome:?}");
    }

    #[test]
    fn every_declared_subsystem_reaches_the_report_with_a_status() {
        let report = rebel_posture_report();
        for subsystem in crate::sandbox::rebel::SUSPENDED
            .iter()
            .chain(crate::sandbox::rebel::NEVER_SUSPENDED)
        {
            assert!(
                report.contains(subsystem),
                "`{subsystem}` is on one of the lists and the report does not name it:\n{report}"
            );
        }
    }

    #[test]
    fn the_survivors_are_marked_still_on_and_nothing_else_is() {
        let report = rebel_posture_report();
        let still_on: Vec<&str> = report
            .lines()
            .filter(|line| line.ends_with("STILL ON"))
            .collect();
        assert_eq!(
            still_on.len(),
            crate::sandbox::rebel::NEVER_SUSPENDED.len(),
            "{still_on:?}"
        );
        for line in &still_on {
            assert!(
                crate::sandbox::rebel::NEVER_SUSPENDED
                    .iter()
                    .any(|s| line.contains(s)),
                "a suspended layer is reported as still on: {line}"
            );
        }
    }

    #[test]
    fn every_name_carries_its_sentence() {
        for subsystem in crate::sandbox::rebel::SUSPENDED
            .iter()
            .chain(crate::sandbox::rebel::NEVER_SUSPENDED)
        {
            assert!(
                REBEL_NOTES.iter().any(|(name, _)| name == subsystem),
                "`{subsystem}` has no plain-English note in REBEL_NOTES"
            );
        }
        for (name, _) in REBEL_NOTES {
            assert!(
                crate::sandbox::rebel::SUSPENDED.contains(name)
                    || crate::sandbox::rebel::NEVER_SUSPENDED.contains(name),
                "REBEL_NOTES describes `{name}`, which Rebel Mode does not suspend"
            );
        }
    }

    #[test]
    fn canceling_writes_nothing() {
        let home = Home::new("rebel-cancel");
        let mut script = Script::new(vec![None], vec![]);
        let outcome = rebel_config(&mut script, &home.layout(), &std::env::current_dir().expect("a directory")).expect("flow runs");
        assert!(matches!(outcome, Outcome::Canceled(_)), "{outcome:?}");
        assert!(!home.layout().config().exists(), "nothing may be written");
    }

    struct Home(std::path::PathBuf);

    impl Home {
        fn new(name: &str) -> Home {
            let root = crate::storage::scratch::root().join(format!(
                "resolute-settings-{}-{}-{:?}",
                name,
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            Home(root)
        }
        fn layout(&self) -> Layout {
            Layout::at(self.0.clone())
        }
        fn read(&self, name: &str) -> String {
            std::fs::read_to_string(self.0.join(name)).unwrap_or_default()
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn index_of(key: &str) -> usize {
        crate::cli::providers::PROVIDERS
            .iter()
            .position(|p| p.key == key)
            .unwrap()
    }

    #[test]
    fn a_provider_of_your_own_pointed_somewhere_new_with_no_key_does_not_keep_the_old_key() {
        use std::io::{BufRead, Write};
        let home = Home::new("own-moved-no-key");
        std::fs::write(
            home.0.join("config.toml"),
            "[providers.lan]\nlabel = \"Lan\"\nadapter = \"openai_compat\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"k-for-lan-a\"\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(home.0.join("config.toml"), std::fs::Permissions::from_mode(0o600)).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let moved = format!("http://{}/v1", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let heard = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (keys, stopping) = (std::sync::Arc::clone(&heard), std::sync::Arc::clone(&stop));
        let recorder = std::thread::spawn(move || {
            while !stopping.load(std::sync::atomic::Ordering::SeqCst) {
                let Ok((mut socket, _)) = listener.accept() else {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    continue;
                };
                let _ = socket.set_nonblocking(false);
                let mut reader = std::io::BufReader::new(socket.try_clone().unwrap());
                let mut key = String::from("no key");
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" { break; }
                    if header.to_ascii_lowercase().starts_with("authorization:") {
                        key = header.trim_end().rsplit(' ').next().unwrap_or_default().to_string();
                    }
                }
                keys.lock().unwrap().push(key);
                let body = r#"{"data":[]}"#;
                let _ = write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        let before = crate::config::load_for_the_daemon(&home.0).unwrap();
        let index = crate::cli::providers::every_provider(Some(&before)).iter().position(|listed| listed.key == "lan").expect("the control failed: your own provider is not listed");
        let mut script = Script::new(vec![Some(index)], vec![Some(moved.as_str()), Some("n"), Some("")]);
        let outcome = model_config(&mut script, &home.layout()).unwrap();
        assert!(matches!(outcome, Outcome::Saved(_)), "the control failed: {outcome:?}");
        let after = crate::config::load_for_the_daemon(&home.0).unwrap();
        let reached = crate::cli::providers::how_a_model_is_reached(Some(&after), "lan");
        assert_eq!(reached.base_url.as_deref(), Some(moved.as_str()), "the control failed: the new address was not saved");
        let adapter = crate::gateway::construct_adapter(crate::gateway::AdapterId::OpenAiCompat, moved.clone(), reached.api_key.clone(), 5).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let listed = runtime.block_on(adapter.list_models());
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        recorder.join().unwrap();
        let heard = heard.lock().unwrap().clone();
        assert!(listed.is_ok(), "the control failed: the new address was not asked: {:?}", listed.err().map(|why| why.to_string()));
        assert!(
            !heard.iter().any(|key| key == "k-for-lan-a"),
            "your own provider, pointed somewhere new and said to take no key, still sent the key kept for its old address: {heard:?}"
        );
    }

    #[test]
    fn a_key_about_to_go_over_plain_http_to_a_public_host_is_named_before_it_is_typed() {
        let said_for = |tag: &str, endpoint: Option<&str>| {
            let home = Home::new(tag);
            let mut script = Script::new(vec![Some(index_of("openrouter"))], vec![endpoint, Some("tk-or-v1-secret"), Some("")]);
            let outcome = model_config(&mut script, &home.layout()).unwrap();
            assert!(matches!(outcome, Outcome::Saved(_)), "the control failed: {outcome:?}");
            script.said.join("\n")
        };
        let built_in = said_for("clear-text-https", None);
        assert!(!built_in.contains("clear text"), "the control failed: the built-in https address was warned about:\n{built_in}");
        let plain = said_for("clear-text-http", Some("http://api.example.com/v1"));
        assert!(plain.contains("clear text") && plain.contains("api.example.com"), "a key about to be sent over plain http to a public host was asked for with no word about it:\n{plain}");
    }

    #[test]
    fn a_provider_and_key_are_written_where_the_layout_expects_them() {
        let home = Home::new("model-ok");
        let mut script = Script::new(
            vec![Some(index_of("openrouter"))],
            vec![None, Some("tk-or-v1-secret"), Some("")],
        );

        let outcome = model_config(&mut script, &home.layout()).unwrap();
        assert!(matches!(outcome, Outcome::Saved(_)), "{outcome:?}");

        let config = home.read("config.toml");
        assert!(config.contains("[providers.openrouter]"), "{config}");
        assert!(config.contains("https://openrouter.ai/api/v1"), "{config}");
        assert!(config.contains("secrets:openrouter.api_key"), "{config}");
        assert!(
            !config.contains("tk-or-v1-secret"),
            "the key must never enter config.toml:\n{config}"
        );
        assert!(home.read("secrets.toml").contains("tk-or-v1-secret"));
    }

    #[test]
    fn a_local_runtime_never_asks_for_a_key() {
        let home = Home::new("model-local");
        let mut script = Script::new(vec![Some(index_of("ollama"))], vec![None, Some("")]);

        let outcome = model_config(&mut script, &home.layout()).unwrap();
        assert!(matches!(outcome, Outcome::Saved(_)), "{outcome:?}");
        let config = home.read("config.toml");
        assert!(config.contains("localhost:11434"), "{config}");
        assert!(
            !config.contains("api_key"),
            "a local runtime got a key prompt:\n{config}"
        );
        assert_eq!(home.read("secrets.toml"), "");
    }

    #[test]
    fn canceling_at_the_key_writes_nothing_at_all() {
        let home = Home::new("model-cancel");
        let mut script = Script::new(vec![Some(index_of("openai"))], vec![None, None]);

        let outcome = model_config(&mut script, &home.layout()).unwrap();
        assert!(matches!(outcome, Outcome::Canceled(_)), "{outcome:?}");
        assert_eq!(
            home.read("config.toml"),
            "",
            "a canceled wizard wrote config"
        );
        assert_eq!(home.read("secrets.toml"), "");
    }

    #[test]
    fn canceling_at_the_provider_list_writes_nothing() {
        let home = Home::new("model-cancel-list");
        let mut script = Script::new(vec![None], vec![]);
        let outcome = model_config(&mut script, &home.layout()).unwrap();
        assert!(matches!(outcome, Outcome::Canceled(_)));
        assert_eq!(home.read("config.toml"), "");
    }

    #[test]
    fn the_provider_wizard_refuses_what_the_page_and_config_set_refuse() {
        for (provider, lines, refused) in [
            ("openrouter", vec![Some("openrouter.ai/api/v1")], "scheme"),
            ("openrouter", vec![None, Some("tk-or-v1-trailing ")], "whitespace"),
            ("openrouter", vec![None, Some("secrets:other.key")], "literal value"),
        ] {
            let home = Home::new("model-refused");
            let mut script = Script::new(vec![Some(index_of(provider))], lines.clone());
            let outcome = model_config(&mut script, &home.layout()).unwrap();
            assert!(
                matches!(outcome, Outcome::Canceled(ref said) if said.contains(refused)),
                "{lines:?} was not refused for `{refused}`: {outcome:?}"
            );
            assert_eq!(home.read("config.toml"), "", "{lines:?} was written");
            assert_eq!(home.read("secrets.toml"), "", "{lines:?} was stored");
        }
    }

    #[test]
    fn a_custom_endpoint_is_required_not_defaulted() {
        let home = Home::new("model-custom");
        let mut script = Script::new(vec![Some(index_of("custom")), Some(0)], vec![Some("Groq"), Some("")]);
        let outcome = model_config(&mut script, &home.layout()).unwrap();
        assert!(
            matches!(outcome, Outcome::Canceled(ref r) if r.contains("endpoint")),
            "{outcome:?}"
        );
        assert_eq!(home.read("config.toml"), "");
    }

    #[test]
    fn a_provider_configured_as_your_own_is_kept_under_its_name_and_listed_after() {
        let home = Home::new("model-own");
        let mut script = Script::new(
            vec![Some(index_of("custom")), Some(0)],
            vec![Some("Groq"), Some("https://api.groq.com/openai/v1"), Some("y"), Some("own-provider-fixture-value-0001"), Some("")],
        );
        let outcome = model_config(&mut script, &home.layout()).unwrap();
        assert!(matches!(outcome, Outcome::Saved(_)), "{outcome:?}");
        let config = home.read("config.toml");
        assert!(
            config.contains("[providers.groq]") && config.contains("label = \"Groq\"") && config.contains("openai_compat"),
            "{config}"
        );
        assert!(!config.contains("own-provider-fixture-value-0001"), "the key entered config.toml:\n{config}");
        assert!(home.read("secrets.toml").contains("own-provider-fixture-value-0001"));

        let loaded = crate::config::load_for_the_daemon(home.layout().root()).unwrap();
        let listed = crate::cli::providers::every_provider(Some(&loaded));
        let at = listed.iter().position(|held| held.key == "groq").expect("the provider configured is not on the list");
        assert!(listed[at].own && listed[at].label == "Groq", "{:?}", listed[at]);
        assert_eq!(at + 1, listed.len() - 1, "the operator's provider is not just above configure-your-own");
    }

    #[test]
    fn control_a_name_already_on_the_list_is_not_taken_for_your_own() {
        let home = Home::new("model-own-taken");
        let mut script = Script::new(vec![Some(index_of("custom"))], vec![Some("OpenAI")]);
        let outcome = model_config(&mut script, &home.layout()).unwrap();
        assert!(matches!(outcome, Outcome::Canceled(ref r) if r.contains("already on the list")), "{outcome:?}");
        assert_eq!(home.read("config.toml"), "");
    }

    #[test]
    fn the_added_date_is_a_real_iso_date() {
        let today = today();
        assert_eq!(today.len(), 10, "{today}");
        let parts: Vec<&str> = today.split('-').collect();
        assert_eq!(parts.len(), 3, "{today}");
        let year: i64 = parts[0].parse().expect("year");
        let month: u32 = parts[1].parse().expect("month");
        let day: u32 = parts[2].parse().expect("day");
        assert!((2024..2100).contains(&year), "{today}");
        assert!((1..=12).contains(&month), "{today}");
        assert!((1..=31).contains(&day), "{today}");
    }

    #[test]
    fn known_epochs_convert_to_the_right_calendar_date() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        assert_eq!(civil_from_days(11_017), (2000, 3, 1));
        assert_eq!(civil_from_days(20_669), (2026, 8, 4));
    }

    #[test]
    fn a_manifest_records_the_date_it_was_added() {
        let home = Home::new("model-date");
        let mut script = Script::new(
            vec![Some(index_of("openrouter"))],
            vec![None, Some("k"), Some("z-ai/glm-5.2")],
        );
        model_config(&mut script, &home.layout()).unwrap();
        let (entries, _) = crate::gateway::store::scan(&home.layout().models());
        let added = entries[0].manifest.added_at.as_deref().unwrap_or_default();
        assert_eq!(added, today(), "added_at should be today, was {added:?}");
    }

    #[test]
    fn the_model_half_writes_a_manifest_the_drawer_can_list() {
        let home = Home::new("model-manifest");
        let mut script = Script::new(
            vec![Some(index_of("openrouter"))],
            vec![None, Some("k"), Some("z-ai/glm-5.2")],
        );
        model_config(&mut script, &home.layout()).unwrap();
        let (entries, problems) = crate::gateway::store::scan(&home.layout().models());
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].manifest.id, "z-ai/glm-5.2");
        assert_eq!(entries[0].manifest.config_key, "openrouter");
    }

    #[test]
    fn web_config_writes_the_provider_and_the_key_separately() {
        let home = Home::new("web-ok");
        let tavily = crate::tools::web::PROVIDERS
            .iter()
            .position(|p| p.id == "tavily")
            .unwrap();
        let mut script = Script::new(vec![Some(tavily)], vec![Some("tvly-secret")]);

        let outcome = web_config(&mut script, &home.layout()).unwrap();
        assert!(matches!(outcome, Outcome::Saved(_)), "{outcome:?}");
        let config = home.read("config.toml");
        assert!(config.contains("provider = \"tavily\""), "{config}");
        assert!(config.contains("secrets:web.api_key"), "{config}");
        assert!(!config.contains("tvly-secret"), "{config}");
        assert!(home.read("secrets.toml").contains("tvly-secret"));
    }

    #[test]
    fn a_web_key_the_page_refuses_is_refused_here_and_nothing_is_written() {
        let home = Home::new("web-refused");
        let tavily = crate::tools::web::PROVIDERS
            .iter()
            .position(|p| p.id == "tavily")
            .unwrap();
        let mut script = Script::new(vec![Some(tavily)], vec![Some("${HOME}")]);
        let outcome = web_config(&mut script, &home.layout()).unwrap();
        let config = std::fs::read_to_string(home.layout().config()).unwrap_or_default();
        let secrets = std::fs::read_to_string(home.layout().secrets()).unwrap_or_default();
        match &outcome {
            Outcome::Canceled(said) => assert!(said.contains("requires a literal value here"), "the refusal is not the one the page gives: {said}"),
            Outcome::Saved(said) => panic!("a reference typed as the web-search key was stored: {said}\n{config}"),
        }
        assert!(!config.contains("tavily") && !secrets.contains("${HOME}"), "the refused key or its provider was written:\n{config}\n{secrets}");
    }

    #[test]
    fn choosing_searxng_asks_for_an_instance_and_no_key() {
        let home = Home::new("web-searxng");
        let searxng = crate::tools::web::PROVIDERS
            .iter()
            .position(|p| p.id == "searxng")
            .unwrap();
        let mut script = Script::new(vec![Some(searxng)], vec![Some("http://box:8888")]);

        web_config(&mut script, &home.layout()).unwrap();
        let config = home.read("config.toml");
        assert!(
            config.contains("base_url = \"http://box:8888\""),
            "{config}"
        );
        assert!(!config.contains("api_key"), "{config}");
    }

    #[test]
    fn switching_providers_clears_the_previous_endpoint_and_key() {
        let home = Home::new("web-switch");
        let providers = crate::tools::web::PROVIDERS;
        let searxng = providers.iter().position(|p| p.id == "searxng").unwrap();
        let tavily = providers.iter().position(|p| p.id == "tavily").unwrap();

        let mut first = Script::new(vec![Some(searxng)], vec![Some("http://box:8888")]);
        web_config(&mut first, &home.layout()).unwrap();
        let mut second = Script::new(vec![Some(tavily)], vec![Some("tvly-secret")]);
        web_config(&mut second, &home.layout()).unwrap();

        let config = home.read("config.toml");
        assert!(
            !config.contains("http://box:8888"),
            "the old instance URL survived a provider switch:\n{config}"
        );
        assert!(config.contains("provider = \"tavily\""), "{config}");
    }

    #[test]
    fn web_search_can_be_turned_off_from_the_menu() {
        let home = Home::new("web-off");
        let off = crate::tools::web::PROVIDERS.len();
        let mut script = Script::new(vec![Some(off)], vec![]);
        let outcome = web_config(&mut script, &home.layout()).unwrap();
        assert!(matches!(outcome, Outcome::Saved(_)));
        assert!(home.read("config.toml").contains("provider = \"off\""));
    }

    #[test]
    fn what_is_written_is_what_the_loader_reads_back() {
        let home = Home::new("roundtrip");
        let mut script = Script::new(
            vec![Some(index_of("anthropic"))],
            vec![None, Some("tk-ant-x"), Some("")],
        );
        model_config(&mut script, &home.layout()).unwrap();
        let cfg = crate::config::from_str_for_test(&home.read("config.toml"));
        assert_eq!(
            cfg.get("providers.anthropic.base_url")
                .and_then(|e| e.node.as_str()),
            Some("https://api.anthropic.com")
        );
    }
}
