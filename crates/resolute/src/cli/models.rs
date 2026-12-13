use crate::events::LicenseClass;
use crate::gateway::manifest::{Fallback, InstructionTier, Manifest, Sampling};
use crate::gateway::{catalog, registry, store};
use crate::storage::Layout;

pub fn run(
    layout: &Layout,
    cfg: Option<&crate::config::Config>,
    args: &[&str],
) -> Result<String, crate::cli::Failure> {
    let json = args.contains(&"--json");
    let args: Vec<&str> = args.iter().copied().filter(|arg| *arg != "--json").collect();
    match args.as_slice() {
        ["list", rest @ ..] if json => {
            parse_flags(&LIST, rest)?;
            models_json(layout, cfg).map_err(Into::into)
        }
        [verb, ..] if json => Err(crate::cli::Failure::general(format!(
            "`resolute models {verb}` has no JSON output (only `models list` does). Run it without `--json`."
        ))),
        ["list", rest @ ..] => {
            parse_flags(&LIST, rest)?;
            list(layout, cfg).map_err(Into::into)
        }
        ["show", id, rest @ ..] => {
            parse_flags(&SHOW, rest)?;
            show(layout, id)
        }
        ["remove", id, rest @ ..] => {
            parse_flags(&REMOVE, rest)?;
            remove(layout, id)
        }
        ["add", rest @ ..] => add(layout, cfg, rest).map_err(Into::into),
        ["edit", id, rest @ ..] => edit(layout, id, rest),
        ["default"] => Ok(default_model_report(layout, cfg)),
        ["default", id] => set_default_model(layout, cfg, id),
        _ => Err(match crate::cli::help_cmd::not_a_command("models", &args) {
            Some(said) => format!("{said}\n{USAGE}"),
            None => USAGE.to_string(),
        }
        .into()),
    }
}

struct Subcommand {
    invocation: &'static str,
    flags: &'static [&'static str],
}

const LIST: Subcommand = Subcommand {
    invocation: "resolute models list",
    flags: &[],
};

const SHOW: Subcommand = Subcommand {
    invocation: "resolute models show",
    flags: &[],
};

const REMOVE: Subcommand = Subcommand {
    invocation: "resolute models remove",
    flags: &[],
};

const ADD: Subcommand = Subcommand {
    invocation: "resolute models add",
    flags: &[
        "backend",
        "id",
        "name",
        "config-key",
        "license-class",
        "window",
        "instruction-tier",
        "description",
    ],
};

const EDIT: Subcommand = Subcommand {
    invocation: "resolute models edit",
    flags: &["instruction-tier", "window", "license-class"],
};

pub(super) fn accepted_flags(sub: &str) -> &'static [&'static str] {
    match sub {
        "add" => ADD.flags,
        "edit" => EDIT.flags,
        _ => &[],
    }
}

fn accepted_providers(cfg: Option<&crate::config::Config>) -> String {
    crate::cli::providers::every_provider(cfg)
        .into_iter()
        .map(|provider| provider.key)
        .collect::<Vec<_>>()
        .join(", ")
}

const USAGE: &str = "usage: resolute models list\n\
     \x20      resolute models show <id>\n\
     \x20      resolute models add --backend <provider> --id <id> \
     [--name <name>] [--config-key <key>] [--license-class <class>] \
     [--window <tokens>] [--instruction-tier <level>] [--description <text>]\n\
     \x20      resolute models remove <id>\n\
     \x20      resolute models edit <id> [--instruction-tier <level>] [--window <tokens>]\n\
     \x20      resolute models default [<id>]";

fn effective_tier(
    id: &str,
    manifest_tier: InstructionTier,
    overrides: &registry::Overrides,
) -> InstructionTier {
    match registry::resolve(id, overrides) {
        (assignment, registry::Source::UserOverride) => assignment.instruction_tier,
        _ => manifest_tier,
    }
}

pub const STARTING_MODEL_KEY: &str = "starting_model";

pub enum StartingModel {
    Chosen(String),
    NotAvailable(String),
    NotChosen,
}

pub fn starting_model(cfg: Option<&crate::config::Config>, installed: &[String]) -> StartingModel {
    let Some(chosen) = cfg
        .and_then(|c| c.get(STARTING_MODEL_KEY))
        .and_then(|e| e.node.as_str())
        .map(str::trim)
        .filter(|id| !id.is_empty())
    else {
        return StartingModel::NotChosen;
    };
    let configured = cfg
        .and_then(|c| c.get("model.id"))
        .and_then(|e| e.node.as_str());
    match installed.iter().any(|id| id == chosen) || configured == Some(chosen) {
        true => StartingModel::Chosen(chosen.to_string()),
        false => StartingModel::NotAvailable(chosen.to_string()),
    }
}

pub fn default_not_available(chosen: &str) -> String {
    format!(
        "`{STARTING_MODEL_KEY}` names `{chosen}`, which is neither in the model store nor `[model]`; starting on `[model]`. Fix: resolute models default <id>"
    )
}

pub fn a_model_this_machine_has(layout: &Layout, config_path: &std::path::Path, id: &str) -> bool {
    let described = crate::storage::atomic::read_regular_text(config_path)
        .ok()
        .and_then(|text| text.parse::<toml_edit::DocumentMut>().ok())
        .and_then(|doc| doc.get("model")?.get("id")?.as_str().map(str::to_string));
    stored_ids(layout).iter().any(|known| known == id) || described.as_deref() == Some(id)
}

fn stored_ids(layout: &Layout) -> Vec<String> {
    store::scan(&layout.models())
        .0
        .into_iter()
        .map(|entry| entry.manifest.id)
        .collect()
}

fn default_model_report(layout: &Layout, cfg: Option<&crate::config::Config>) -> String {
    let configured = cfg
        .and_then(|c| c.get("model.id"))
        .and_then(|e| e.node.as_str())
        .map(str::to_string);
    match (starting_model(cfg, &stored_ids(layout)), configured) {
        (StartingModel::Chosen(id), _) => format!(
            "Default: `{id}` ({STARTING_MODEL_KEY}). One run: --model <id>"
        ),
        (StartingModel::NotAvailable(id), _) => default_not_available(&id),
        (StartingModel::NotChosen, Some(id)) => format!(
            "Default: `{id}` (from [model]). Choose: resolute models default <id>"
        ),
        (StartingModel::NotChosen, None) => "Default: none ([model] names none). Set: resolute setup model"
            .to_string(),
    }
}

fn set_default_model(
    layout: &Layout,
    cfg: Option<&crate::config::Config>,
    id: &str,
) -> Result<String, crate::cli::Failure> {
    let stored = stored_ids(layout);
    let configured = cfg
        .and_then(|c| c.get("model.id"))
        .and_then(|e| e.node.as_str());
    if !stored.iter().any(|known| known == id) && configured != Some(id) {
        let known: Vec<&str> = stored.iter().map(String::as_str).chain(configured).collect();
        return Err(crate::cli::Failure::not_found(match known.is_empty() {
            true => format!(
                "`{id}` is not a model this machine has (it has none). Add: resolute models add"
            ),
            false => format!(
                "`{id}` is not a model this machine has. It has {}.",
                known.join(", ")
            ),
        }));
    }
    crate::daemon::settings::write_where_it_belongs(layout, &layout.config(), STARTING_MODEL_KEY, id)
        .map_err(|refusal| crate::cli::Failure::general(refusal.message()))?;
    Ok(format!(
        "Default: `{id}`. One run: --model <id>. Back to [model]: resolute config unset {STARTING_MODEL_KEY}"
    ))
}

fn listed_models(layout: &Layout, cfg: Option<&crate::config::Config>) -> Result<(Vec<[String; 6]>, Vec<String>), String> {
    if let Some(said) = store::could_not_be_read(&layout.models()) { return Err(said); }
    let (overrides, _) = registry::Overrides::load(layout);
    let (mut found, mut problems) = store::scan(&layout.models());
    for entry in &mut found {
        if let Some(class) = registry::stated_license_class(&entry.manifest.id, &overrides)
            && let Some(warning) = crate::gateway::manifest::reconcile_license_class(&mut entry.manifest, Some(class.as_str()))
        {
            problems.push(warning.to_string());
        }
    }
    let mut rows: Vec<[String; 6]> = found.iter().map(|entry| {
        let model = &entry.manifest;
        [model.id.clone(), model.name.clone(), model.config_key.clone(), model.backend.clone(), model.license_class.clone(), effective_tier(&model.id, model.instruction_tier, &overrides).as_str().to_string()]
    }).collect();
    if let Some(cfg) = cfg
        && let Some(id) = cfg.get("model.id").and_then(|entry| entry.node.as_str()).filter(|id| !id.is_empty())
        && let Some(row) = rows.iter_mut().find(|row| row[0] == id)
    {
        let backend = cfg.get("model.backend").and_then(|entry| entry.node.as_str()).unwrap_or_default();
        let adapter = crate::cli::providers::find_listed(Some(cfg), backend).map(|provider| provider.adapter.as_str()).unwrap_or(backend);
        row[2] = backend.to_string();
        row[3] = adapter.to_string();
    }
    if let Some(cfg) = cfg
        && let Some(id) = cfg.get("model.id").and_then(|entry| entry.node.as_str()).filter(|id| !id.is_empty())
        && !rows.iter().any(|row| row[0] == id)
    {
        let backend = cfg.get("model.backend").and_then(|entry| entry.node.as_str()).unwrap_or_default();
        let (assignment, _) = registry::resolve(id, &overrides);
        let adapter = crate::cli::providers::find_listed(Some(cfg), backend).map(|provider| provider.adapter.as_str()).unwrap_or(backend);
        rows.push([id.to_string(), id.to_string(), backend.to_string(), adapter.to_string(), registry::license_class_of(&found, &overrides, id, Some(cfg)).as_str().to_string(), assignment.instruction_tier.as_str().to_string()]);
        rows.sort_by(|a, b| a[0].cmp(&b[0]));
    }
    Ok((rows, problems))
}

fn models_json(layout: &Layout, cfg: Option<&crate::config::Config>) -> Result<String, String> {
    let (rows, problems) = listed_models(layout, cfg)?;
    let models: Vec<serde_json::Value> = rows.iter().map(|row| serde_json::json!({
        "id": row[0], "name": row[1], "provider": row[2], "adapter": row[3], "license_class": row[4], "tier": row[5],
    })).collect();
    Ok(serde_json::json!({"models": models, "problems": problems}).to_string())
}

fn list(layout: &Layout, cfg: Option<&crate::config::Config>) -> Result<String, String> {
    let (rows, problems) = listed_models(layout, cfg)?;
    let mut out = String::new();
    for problem in &problems { out.push_str(&format!("warning: {problem}\n")); }
    if !problems.is_empty() { out.push('\n'); }
    if rows.is_empty() {
        out.push_str("No models configured. Add: resolute models add --backend <provider> --id <id>");
        return Ok(out);
    }

    let headers = ["ID", "Name", "Provider", "Adapter", "License Class", "Tier"];
    let mut widths = headers.map(str::len);
    for row in &rows {
        for (i, cell) in row.iter().enumerate() {
            widths[i] = widths[i].max(crate::cli::table::cell(cell).display_columns());
        }
    }

    out.push_str(&render_row(&headers.map(String::from), &widths));
    for row in &rows {
        out.push_str(&render_row(row, &widths));
    }
    let manifests = store::scan(&layout.models()).0;
    if let Some(id) = cfg.and_then(|cfg| cfg.get("model.id")).and_then(|entry| entry.node.as_str())
        && manifests.iter().any(|entry| entry.manifest.id == id)
    {
        out.push_str(&format!("\nnote: {}", served_by_the_model_table(id)));
    }
    Ok(out.trim_end().to_string())
}

pub fn served_by_the_model_table(id: &str) -> String {
    format!(
        "`{id}` is also `[model]` in config.toml; sessions on it use [model]'s address and key (manifest kept). To use this manifest instead: point [model] elsewhere with resolute setup model."
    )
}

fn render_row(cells: &[String; 6], widths: &[usize; 6]) -> String {
    let mut line = String::new();
    for (i, cell) in cells.iter().enumerate() {
        let cell = crate::cli::table::cell(cell);
        if i + 1 == cells.len() {
            line.push_str(&cell);
        } else {
            line.push_str(&format!("{cell:<width$}  ", width = widths[i]));
        }
    }
    line.push('\n');
    line
}

fn show(layout: &Layout, id: &str) -> Result<String, crate::cli::Failure> {
    let (found, problems) = store::scan(&layout.models());
    let entry = found.iter().find(|entry| entry.manifest.id == id).ok_or_else(|| {
        if let Ok(dir) = store::dir_for(&layout.models(), id) {
            let prefix = format!("{}:", dir.display());
            if let Some(why) = problems.iter().find(|why| why.starts_with(&prefix)) {
                return crate::cli::Failure::general(why.clone());
            }
        }
        crate::cli::Failure::not_found(format!("no model `{id}` is configured"))
    })?;
    let (overrides, _) = registry::Overrides::load(layout);
    let effective = effective_tier(id, entry.manifest.instruction_tier, &overrides);
    let mut out = format!(
        "{}\n\n{}",
        entry.dir.join("manifest.toml").display(),
        store::render(&entry.manifest)
            .trim_end()
            .lines()
            .map(|line| crate::cli::table::cell(line).to_string())
            .collect::<Vec<_>>()
            .join("\n")
    );
    if effective != entry.manifest.instruction_tier {
        out.push_str(&format!(
            "\n\n# In force: instruction_tier = \"{}\", from license-overrides.toml (overrides the manifest's add-time value).",
            effective.as_str()
        ));
    }
    if entry.manifest.vision.is_some() {
        out.push_str(
            "\n\n# vision = true: images from tools and servers are sent with their `[image: ...]` line.",
        );
    }
    Ok(out)
}

fn remove(layout: &Layout, id: &str) -> Result<String, crate::cli::Failure> {
    let models_root = layout.models();
    if !store::dir_for(&models_root, id)?
        .join("manifest.toml")
        .is_file()
    {
        return Err(crate::cli::Failure::not_found(format!(
            "no model `{id}` is configured"
        )));
    }
    let dir = store::remove(&models_root, id)?;
    Ok(format!("Removed `{id}` ({}).", dir.display()))
}

const PLACEHOLDER_WINDOW: u32 = 128_000;

fn add(
    layout: &Layout,
    cfg: Option<&crate::config::Config>,
    args: &[&str],
) -> Result<String, String> {
    add_checked(layout, cfg, args, &mut || Ok(()))
}

pub(crate) fn add_checked(layout: &Layout, cfg: Option<&crate::config::Config>, args: &[&str], admit: &mut dyn FnMut() -> Result<(), String>) -> Result<String, String> {
    add_saying(layout, cfg, args, admit, Surface::CommandLine)
}

pub(crate) fn add_checked_from_a_page(layout: &Layout, cfg: Option<&crate::config::Config>, args: &[&str], admit: &mut dyn FnMut() -> Result<(), String>) -> Result<String, String> {
    add_saying(layout, cfg, args, admit, Surface::Page)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Surface {
    CommandLine,
    Page,
}

fn add_saying(layout: &Layout, cfg: Option<&crate::config::Config>, args: &[&str], admit: &mut dyn FnMut() -> Result<(), String>, surface: Surface) -> Result<String, String> {
    if args.is_empty() {
        return Err(
            "usage: resolute models add --backend <provider> --id <id>\n\nThe wizard (resolute setup model) writes [model] only, no manifest."
                .to_string(),
        );
    }

    let flags = parse_flags(&ADD, args)?;
    let id = flags.require("id")?;
    let named = flags.require("backend")?;

    let provider = crate::cli::providers::find_listed(cfg, &named).ok_or_else(|| {
        format!(
            "`{named}` is not a provider. --backend takes the name model.backend takes: {}.",
            accepted_providers(cfg)
        )
    })?;
    let adapter = provider.adapter.as_str().to_string();

    let models_root = layout.models();
    if store::dir_for(&models_root, &id)?
        .join("manifest.toml")
        .is_file()
    {
        return Err(format!(
            "`{id}` is already configured. Change: resolute models edit. License class: remove and re-add (frozen at add time)."
        ));
    }

    let (overrides, mut notices) = registry::Overrides::load(layout);
    let (assignment, _) = registry::resolve(&id, &overrides);

    let implied = registry::stated_license_class(&id, &overrides).is_none()
        .then(|| registry::class_for_provider(&provider.key))
        .filter(|class| *class != registry::DEFAULT_ASSIGNMENT.license_class);

    if registry::stated_license_class(&id, &overrides).is_none()
        && implied.is_none()
        && flags.get("license-class").is_none()
    {
        notices.push(registry::not_in_registry_notice(&id));
    }

    let license_class = match flags.get("license-class") {
        Some(raw) => LicenseClass::parse(raw).ok_or_else(|| {
            format!(
                "`{raw}` is not a license class: own, permissive-reviewed, restricted, proprietary."
            )
        })?,
        None => implied.unwrap_or(assignment.license_class),
    };
    let instruction_tier = match flags.get("instruction-tier") {
        Some(raw) => InstructionTier::parse(raw).ok_or_else(|| {
            format!(
                "`{raw}` is not an instruction tier. It takes {}.",
                InstructionTier::accepted()
            )
        })?,
        None => assignment.instruction_tier,
    };

    let config_key = flags
        .get("config-key")
        .cloned()
        .unwrap_or_else(|| provider.key.clone());

    let configured_endpoint = cfg
        .and_then(|held| held.get(&format!("providers.{config_key}.base_url")))
        .and_then(|entry| entry.node.as_str())
        .map(str::trim)
        .is_some_and(|given| !given.is_empty());
    if !configured_endpoint && provider.base_url.is_empty() {
        notices.push(format!(
            "`{}` has no built-in address; `{id}` cannot run until `providers.{config_key}.base_url` is set in config.toml ({adapter} adapter).",
            provider.key
        ));
    }

    let wants_lookup = flags.get("window").is_none() || flags.get("name").is_none();
    let listed = if wants_lookup {
        catalog_lookup(cfg, &config_key, &id, &mut notices)
    } else {
        None
    };

    let window = match flags.get("window") {
        Some(raw) => raw
            .parse::<u32>()
            .ok()
            .filter(|tokens| *tokens > 0)
            .ok_or_else(|| format!("`--window {raw}` is not a token count."))?,
        None => match listed.as_ref().and_then(|e| e.context_length) {
            Some(window) => window,
            None => {
                notices.push(format!(
                    "No --window given and none read from `[providers.{config_key}]`; placeholder {PLACEHOLDER_WINDOW}. Set the real window (the context bar and oversized-result threshold use it): `resolute models edit {id} --window <tokens>`"
                ));
                PLACEHOLDER_WINDOW
            }
        },
    };

    let name = flags
        .get("name")
        .cloned()
        .or_else(|| listed.as_ref().and_then(|e| e.name.clone()))
        .unwrap_or_else(|| id.rsplit('/').next().unwrap_or(id.as_str()).to_string());

    let manifest = Manifest {
        id: id.clone(),
        name,
        description: flags.get("description").cloned(),
        backend: adapter.clone(),
        license_class: license_class.as_str().to_string(),
        added_at: None,
        added_by: None,
        config_key: config_key.clone(),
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
        instruction_tier,
        fallback: Fallback::default(),
        unknown_fields: Vec::new(),
    };

    admit()?;
    let path = store::write(&models_root, &manifest)?;

    let mut out = format!(
        "Added `{id}`.\n  manifest:      {}\n  provider:      {}\n  \
         adapter:       {adapter}\n  \
         license class: {} (frozen; remove and re-add to change)\n  \
         tier:          {}\n  config key:    [providers.{config_key}] in config.toml\n  \
         window:        {window}",
        path.display(),
        provider.key,
        license_class.as_str(),
        instruction_tier.as_str(),
    );
    let reached = crate::cli::providers::how_this_model_is_reached(cfg, Some(&id), &config_key);
    let address = match &reached.base_url {
        Some(url) if reached.served_by_the_model_table => format!("{} (from [model])", crate::cli::providers::without_userinfo(url)),
        Some(url) if reached.its_own_address => format!(
            "{} ({}'s built-in address)",
            crate::cli::providers::without_userinfo(url),
            provider.label
        ),
        Some(url) => format!("{} (from [providers.{config_key}])", crate::cli::providers::without_userinfo(url)),
        None => format!("none. Set: providers.{config_key}.base_url"),
    };
    let key = match reached.key_setting.as_deref() {
        Some("model.api_key") => format!("model.api_key (stored by resolute setup for {config_key})"),
        Some(setting) => setting.to_string(),
        None if provider.needs_key => format!("none; required to run. Set the [providers.{config_key}] key: /model-config in a session, or Settings > Providers on the dashboard"),
        None => "none (not needed)".to_string(),
    };
    out.push_str(&format!("\n  address:       {address}\n  key:           {key}"));
    if let Some(host) = reached.base_url.as_deref().filter(|_| reached.key_setting.is_some()).and_then(crate::cli::providers::the_key_travels_in_clear_text_to) {
        out.push_str(&format!(
            "\n\nnote: {host} is reached over plain http, so the API key travels to it in clear text and anyone on the way can read it. Give [providers.{config_key}] an https:// base_url, unless {host} is yours on a network you trust."
        ));
    }
    if reached.served_by_the_model_table {
        out.push_str(&format!("\n\nnote: {}", served_by_the_model_table(&id)));
    }
    for notice in notices {
        out.push_str(&format!("\n\nnote: {notice}"));
    }
    if surface == Surface::CommandLine && !a_default_model_is_set(cfg) {
        out.push_str(
            &format!(
                "\n\nnote: manifest written; [model] in config.toml is unset, so no session starts on it yet. Start sessions on it: `resolute models default {id}`"
            ),
        );
    }
    Ok(out)
}

fn a_default_model_is_set(cfg: Option<&crate::config::Config>) -> bool {
    cfg.and_then(|cfg| cfg.get("model.id"))
        .and_then(|entry| entry.node.as_str())
        .is_some_and(|id| !id.trim().is_empty())
}

const CATALOG_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

fn catalog_lookup(
    cfg: Option<&crate::config::Config>,
    config_key: &str,
    id: &str,
    notices: &mut Vec<String>,
) -> Option<catalog::Entry> {
    let cfg = cfg?;
    let field = |name: &str| {
        cfg.get(&format!("providers.{config_key}.{name}"))
            .and_then(|e| e.node.as_str())
            .map(str::to_string)
    };
    let base_url = field("base_url")?;

    match catalog::fetch(&base_url, field("api_key").as_deref(), CATALOG_TIMEOUT) {
        Ok(entries) => match entries.into_iter().find(|e| e.id == id) {
            Some(entry) => Some(entry),
            None => {
                notices.push(format!(
                    "`{id}` is not in the model list from `[providers.{config_key}]`; manifest written anyway. If turns return 404, check the id."
                ));
                None
            }
        },
        Err(reason) => {
            let reason = crate::sandbox::redaction::from_config(Some(cfg)).redact(&reason.to_string()).0;
            notices.push(format!(
                "Could not read the model list from `[providers.{config_key}]` ({reason}); using the command-line values."
            ));
            None
        }
    }
}

fn edit(layout: &Layout, id: &str, args: &[&str]) -> Result<String, crate::cli::Failure> {
    let flags = parse_flags(&EDIT, args)?;
    if flags.get("license-class").is_some() {
        return Err(registry::FROZEN_AT_CONFIG_TIME.to_string().into());
    }
    let tier = flags
        .get("instruction-tier")
        .map(|raw| {
            InstructionTier::parse(raw).ok_or_else(|| {
                format!(
                    "`{raw}` is not an instruction tier. It takes {}.",
                    InstructionTier::accepted()
                )
            })
        })
        .transpose()?;
    let window = flags
        .get("window")
        .map(|raw| {
            raw.parse::<u32>()
                .ok()
                .filter(|tokens| *tokens > 0)
                .ok_or_else(|| format!("`--window {raw}` is not a token count."))
        })
        .transpose()?;
    if tier.is_none() && window.is_none() {
        return Err(
            "usage: resolute models edit <id> [--instruction-tier <level>] [--window <tokens>]"
                .to_string()
                .into(),
        );
    }

    let (found, _) = store::scan(&layout.models());
    let Some(entry) = found.iter().find(|e| e.manifest.id == id) else {
        return Err(crate::cli::Failure::not_found(format!(
            "no model `{id}` is configured"
        )));
    };

    let mut said = Vec::new();
    if let Some(tokens) = window {
        said.push(set_manifest_window(&entry.dir, id, tokens)?);
    }
    if let Some(to) = tier {
        said.push(set_tier(layout, id, to)?);
    }
    Ok(said.join("\n\n"))
}

fn set_manifest_window(dir: &std::path::Path, id: &str, tokens: u32) -> Result<String, crate::cli::Failure> {
    let path = dir.join("manifest.toml");
    let body = crate::storage::atomic::read_regular_text(&path)
        .map_err(|err| format!("{} could not be read ({err}), so nothing was changed.", path.display()))?;
    let mut doc: toml_edit::DocumentMut = body
        .parse()
        .map_err(|err| format!("{}: not valid TOML ({err}), so nothing was changed.", path.display()))?;
    if doc.get("context").and_then(|item| item.as_table()).is_none() {
        doc["context"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    doc["context"]["window"] = toml_edit::value(i64::from(tokens));
    crate::storage::atomic::write_replace(
        &path,
        doc.to_string().as_bytes(),
        crate::storage::perms::Policy::configured_for_operator(),
        crate::storage::perms::Class::Data,
    )
    .map_err(|err| format!("{}: {err}", path.display()))?;
    Ok(format!(
        "`{id}` context window: {tokens} tokens. Written to {}.",
        path.display()
    ))
}

fn set_tier(layout: &Layout, id: &str, to: InstructionTier) -> Result<String, crate::cli::Failure> {
    #[cfg(test)]
    { set_tier_observed(layout, id, to, &|| {}) }
    #[cfg(not(test))]
    { set_tier_observed(layout, id, to) }
}

fn set_tier_observed(layout: &Layout, id: &str, to: InstructionTier, #[cfg(test)] before_edit_read: &dyn Fn()) -> Result<String, crate::cli::Failure> {
    let (overrides, _) = registry::Overrides::load(layout);
    let (before, _) = registry::resolve(id, &overrides);

    #[cfg(test)]
    before_edit_read();
    let path = layout.license_overrides();
    let guard = crate::storage::lock::exclusive(&path);
    if !guard.was_taken() {
        return Err(format!(
            "{} could not be locked for writing ({}); nothing changed. Fix: make its directory writable by your account, then run this again.",
            path.display(),
            std::io::Error::from(guard.refused_kind())
        )
        .into());
    }
    let body = match crate::storage::atomic::read_regular_text(&path) {
        Ok(body) => body,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => {
            return Err(format!(
                "{} could not be read ({err}); nothing changed (writing would drop its other overrides). Fix: make it readable by your account, then run this again.",
                path.display()
            )
            .into());
        }
    };
    let mut doc: toml_edit::DocumentMut = body
        .parse()
        .map_err(|err| format!("{}: not valid TOML ({err})", path.display()))?;

    if doc
        .get("model")
        .and_then(|m| m.as_array_of_tables())
        .is_none()
    {
        doc["model"] = toml_edit::Item::ArrayOfTables(toml_edit::ArrayOfTables::new());
    }
    let array = doc["model"].as_array_of_tables_mut().expect("just ensured");

    let existing = array
        .iter()
        .position(|t| t.get("id").and_then(|v| v.as_str()) == Some(id));
    match existing {
        Some(index) => {
            array.get_mut(index).expect("just found")["instruction_tier"] =
                toml_edit::value(to.as_str());
        }
        None => {
            let mut table = toml_edit::Table::new();
            table["id"] = toml_edit::value(id);
            table["instruction_tier"] = toml_edit::value(to.as_str());
            array.push(table);
        }
    }
    crate::storage::atomic::write_replace(
        &path,
        doc.to_string().as_bytes(),
        crate::storage::perms::Policy::default(),
        crate::storage::perms::Class::Data,
    )
    .map_err(|err| format!("{}: {err}", path.display()))?;

    Ok(format!(
        "{}\n\nWritten to {}.",
        crate::gateway::manifest::tier_override_warning(id, before.instruction_tier, to),
        path.display()
    ))
}

struct Flags(Vec<(String, String)>);

impl Flags {
    fn get(&self, key: &str) -> Option<&String> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    fn require(&self, key: &str) -> Result<String, String> {
        self.get(key)
            .cloned()
            .ok_or_else(|| format!("`--{key}` is required.\n\n{USAGE}"))
    }
}

fn parse_flags(command: &Subcommand, args: &[&str]) -> Result<Flags, String> {
    let mut pairs = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = args[i];
        let key = arg
            .strip_prefix("--")
            .ok_or_else(|| format!("unexpected argument `{arg}`.\n\n{USAGE}"))?;
        if !command.flags.contains(&key) {
            return Err(unaccepted(command, key));
        }
        let value = args
            .get(i + 1)
            .filter(|v| !v.starts_with("--"))
            .ok_or_else(|| format!("`--{key}` needs a value.\n\n{USAGE}"))?;
        pairs.push((key.to_string(), (*value).to_string()));
        i += 2;
    }
    Ok(Flags(pairs))
}

fn unaccepted(command: &Subcommand, given: &str) -> String {
    let invocation = command.invocation;
    if command.flags.is_empty() {
        return format!("`{invocation}` takes no flags, and `--{given}` was given.\n\n{USAGE}");
    }
    let accepted = command
        .flags
        .iter()
        .map(|flag| format!("--{flag}"))
        .collect::<Vec<_>>()
        .join(", ");
    let nearest = command
        .flags
        .iter()
        .map(|flag| (edit_distance(given, flag), *flag))
        .filter(|(distance, _)| *distance <= 2)
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, flag)| flag);
    match nearest {
        Some(flag) => format!(
            "`{invocation}` does not take `--{given}`. The nearest one it takes is \
             `--{flag}`. It takes {accepted}.\n\nNothing was written."
        ),
        None => format!(
            "`{invocation}` does not take `--{given}`. It takes {accepted}.\n\nNothing was \
             written."
        ),
    }
}

fn edit_distance(from: &str, to: &str) -> usize {
    let from: Vec<char> = from.chars().collect();
    let to: Vec<char> = to.chars().collect();
    let mut row: Vec<usize> = (0..=to.len()).collect();
    for (index, left) in from.iter().enumerate() {
        let mut corner = row[0];
        row[0] = index + 1;
        for (offset, right) in to.iter().enumerate() {
            let replace = corner + usize::from(left != right);
            corner = row[offset + 1];
            row[offset + 1] = replace.min(row[offset + 1] + 1).min(row[offset] + 1);
        }
    }
    row[to.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(tag: &str) -> (Layout, std::path::PathBuf) {
        let root = crate::storage::scratch::root()
            .join(format!("resolute-models-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        (Layout::at(&root), root)
    }

    #[test]
    fn a_tier_only_override_keeps_a_local_models_implied_class_on_readd() {
        let (layout, root) = layout("local-tier-readd");
        for explicit in [false, true] {
            std::fs::write(layout.license_overrides(), if explicit {
                "[[model]]\nid = \"local/sample\"\nlicense_class = \"restricted\"\ninstruction_tier = \"high\"\n"
            } else {
                "[[model]]\nid = \"local/sample\"\ninstruction_tier = \"high\"\n"
            }).unwrap();
            for _ in 0..2 {
                run(&layout, None, &["add", "--backend", "ollama", "--id", "local/sample", "--window", "8000"]).unwrap();
                let models = store::scan(&layout.models()).0;
                assert_eq!(models[0].manifest.license_class, if explicit { "restricted" } else { "own" });
                assert_eq!(models[0].manifest.instruction_tier, InstructionTier::High);
                run(&layout, None, &["remove", "local/sample"]).unwrap();
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn command_model_lists_reconcile_stale_classes_and_preserve_unstated_classes() {
        model_lists_reconcile_stale_classes(false);
    }

    #[test]
    fn page_model_lists_reconcile_stale_classes_and_preserve_unstated_classes() {
        model_lists_reconcile_stale_classes(true);
    }

    fn model_lists_reconcile_stale_classes(page: bool) {
        let (layout, root) = layout(if page { "page-list-reconciled-class" } else { "command-list-reconciled-class" });
        for id in ["local/stale", "local/kept"] {
            run(&layout, None, &["add", "--backend", "ollama", "--id", id, "--window", "8000"]).unwrap();
        }
        std::fs::write(layout.license_overrides(), "[[model]]\nid = \"local/stale\"\nlicense_class = \"restricted\"\n").unwrap();
        let rows = if page {
            crate::daemon::models::installed(&layout, None)
        } else {
            serde_json::from_str(&run(&layout, None, &["list", "--json"]).unwrap()).unwrap()
        };
        for (id, class) in [("local/stale", "restricted"), ("local/kept", "own")] {
            let row = rows["models"].as_array().unwrap().iter().find(|row| row["id"] == id).unwrap();
            assert_eq!(row["license_class"], class, "{rows}");
        }
        if !page {
            let text = run(&layout, None, &["list"]).unwrap();
            assert!(text.lines().any(|line| line.contains("local/stale") && line.contains("restricted")), "{text}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_tier_only_override_keeps_an_unlisted_remote_models_license_notice() {
        let root = crate::storage::scratch::root().join(format!("models-remote-tier-notice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let layout = Layout::at(&root);
        for tier_only in [false, true] {
            std::fs::write(layout.license_overrides(), if tier_only {
                "[[model]]\nid = \"remote/sample\"\ninstruction_tier = \"high\"\n"
            } else { "" }).unwrap();
            let added = run(&layout, None, &["add", "--backend", "openai", "--id", "remote/sample", "--window", "8000", "--name", "remote sample"]).unwrap();
            assert!(added.contains(&registry::not_in_registry_notice("remote/sample")), "tier_only={tier_only}: {added}");
            run(&layout, None, &["remove", "remote/sample"]).unwrap();
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_tier_edit_refuses_a_pipe_without_replacing_other_overrides() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"[[model]]\nid=\"kept/model\"\ninstruction_tier=\"low\"\n", |fixture, fifo| {
            let l = Layout::at(fixture.parent().unwrap().join("tier-home"));
            std::fs::create_dir_all(l.root()).unwrap();
            let result = crate::storage::atomic::regular_file_tests::relocated(fixture, &l.license_overrides(), || {
                set_tier(&l, "sample/model", InstructionTier::High).map(|_| ()).map_err(|error| error.to_string())
            });
            if fifo {
                let why = result.unwrap_err();
                assert!(why.contains("not a regular file") && why.contains(&fixture.display().to_string()), "{why}");
            } else {
                assert!(result.is_ok(), "{result:?}");
                let text = std::fs::read_to_string(fixture).unwrap();
                assert!(text.contains("kept/model") && text.contains("sample/model") && text.contains("high"));
            }
            std::fs::remove_dir_all(l.root()).unwrap();
        });
    }

    #[test]
    fn a_tier_edit_refuses_an_override_replaced_by_a_pipe_after_loading() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"", |fixture, fifo| {
            let l = Layout::at(fixture.parent().unwrap().join("tier-race-home"));
            std::fs::create_dir_all(l.root()).unwrap();
            let target = l.license_overrides();
            std::fs::write(&target, "[[model]]\nid=\"kept/model\"\ninstruction_tier=\"low\"\n").unwrap();
            let reached = std::cell::Cell::new(false);
            let result = set_tier_observed(&l, "sample/model", InstructionTier::High, &|| {
                reached.set(true);
                if fifo { std::fs::rename(fixture, &target).unwrap(); }
            });
            assert!(reached.get());
            if fifo {
                let why = result.unwrap_err().to_string();
                assert!(why.contains("not a regular file") && why.contains(&target.display().to_string()), "{why}");
                std::fs::rename(&target, fixture).unwrap();
            } else {
                assert!(result.is_ok());
                let text = std::fs::read_to_string(&target).unwrap();
                assert!(text.contains("kept/model") && text.contains("sample/model") && text.contains("high"));
            }
            std::fs::remove_dir_all(l.root()).unwrap();
        });
    }

    #[test]
    fn a_tier_edit_does_not_write_over_an_overrides_file_it_could_not_read() {
        use std::os::unix::fs::PermissionsExt;
        let (l, root) = layout("unreadable-overrides");
        run(&l, None, &["add", "--backend", "openai", "--id", "vendor/one"]).unwrap();
        let path = l.license_overrides();
        let held = "[[model]]\nid = \"vendor/other\"\nlicense_class = \"restricted\"\n";
        std::fs::write(&path, held).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let edited = edit(&l, "vendor/one", &["--instruction-tier", "high"]);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let after = std::fs::read_to_string(&path).expect("the overrides file reads back");
        let _ = std::fs::remove_dir_all(&root);
        let said = match edited {
            Ok(said) => panic!("an overrides file that could not be read was written over (it said {said:?}): {after}"),
            Err(failure) => failure.to_string(),
        };
        assert_eq!(after, held, "the overrides file changed although the edit was refused");
        assert!(said.contains("could not be read") && said.contains("nothing changed"), "{said}");
    }

    #[test]
    fn a_tier_edit_writes_a_first_overrides_file_when_there_is_none() {
        let (l, root) = layout("first-overrides");
        run(&l, None, &["add", "--backend", "openai", "--id", "vendor/one"]).unwrap();
        let edited = edit(&l, "vendor/one", &["--instruction-tier", "high"]);
        let after = std::fs::read_to_string(l.license_overrides());
        let _ = std::fs::remove_dir_all(&root);
        assert!(edited.is_ok(), "the control failed: {:?}", edited.map_err(|f| f.to_string()));
        assert!(after.is_ok_and(|text| text.contains("vendor/one")), "the control failed: nothing was written");
    }

    #[test]
    fn a_local_backend_is_own_without_the_operator_saying_so() {
        let (l, root) = layout("localown");
        let text = run(
            &l,
            None,
            &["add", "--backend", "llamacpp", "--id", "local/my-gguf"],
        )
        .unwrap();
        assert!(
            text.contains("license class: own"),
            "a local backend was not assigned `own`:\n{text}"
        );
        assert!(
            !text.contains("not on the license list built into Resolute"),
            "the operator was still nudged to override a class the backend \
             already answered:\n{text}"
        );

        let (l2, root2) = layout("localown-control");
        let text = run(
            &l2,
            None,
            &[
                "add",
                "--backend",
                "openai",
                "--id",
                "vendor/secret-model",
            ],
        )
        .unwrap();
        assert!(
            text.contains("license class: proprietary"),
            "an API adapter stopped failing safe:\n{text}"
        );
        assert!(
            text.contains("not on the license list built into Resolute"),
            "the override nudge is gone from the case that needs it:\n{text}"
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&root2);
    }

    #[test]
    fn show_says_what_a_declared_vision_sends_the_model() {
        let (l, root) = layout("vision");
        run(&l, None, &["add", "--backend", "openai", "--id", "vendor/sees"]).unwrap();
        let plain = run(&l, None, &["show", "vendor/sees"]).unwrap();
        assert!(!plain.contains("sends this model an image"), "{plain}");
        let manifest = store::dir_for(&l.models(), "vendor/sees").unwrap().join("manifest.toml");
        let text = std::fs::read_to_string(&manifest).unwrap();
        std::fs::write(&manifest, text.replace("[capabilities]\n", "[capabilities]\nvision = true\n")).unwrap();
        let declared = run(&l, None, &["show", "vendor/sees"]).unwrap();
        assert!(declared.contains("vision = true"), "{declared}");
        assert!(declared.contains("`[image: ...]`"), "{declared}");
        assert!(declared.contains("images from tools and servers are sent"), "{declared}");
        assert!(!declared.contains("changes nothing"), "show still says vision changes nothing a model receives: {declared}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_add_says_which_address_and_key_the_model_will_use() {
        for (tag, config, address, key) in [
            (
                "setup-left",
                "[model]\nbackend = \"openrouter\"\nid = \"openai/gpt-chosen\"\napi_key = \"the-stored-key\"\n",
                "(OpenRouter's built-in address)",
                "key:           model.api_key (stored by resolute setup for openrouter)",
            ),
            (
                "written",
                "[providers.openrouter]\nbase_url = \"http://127.0.0.1:9/api/v1\"\napi_key = \"the-written-key\"\n",
                "address:       http://127.0.0.1:9/api/v1 (from [providers.openrouter])",
                "key:           providers.openrouter.api_key",
            ),
            (
                "elsewhere",
                "[model]\nbackend = \"deepseek\"\nid = \"deepseek/chosen\"\napi_key = \"sk-other\"\n",
                "(OpenRouter's built-in address)",
                "key:           none; required to run. Set the [providers.openrouter] key: /model-config in a session, or Settings > Providers on the dashboard",
            ),
        ] {
            let (l, _root) = layout(&format!("add-says-where-{tag}"));
            let cfg = crate::config::from_str_for_test(config);
            let said = run(&l, Some(&cfg), &["add", "--backend", "openrouter", "--id", "z-ai/glm-5.3", "--window", "200000"]).unwrap();
            assert!(said.contains(address) && said.contains(key), "{tag}: the add does not say where the model will connect and with which key:\n{said}");
            assert!(!said.contains("the-stored-key") && !said.contains("the-written-key") && !said.contains("sk-other"), "{tag}: the add printed a key:\n{said}");
        }
        let (l, _root) = layout("add-says-where-another-host");
        let cfg = crate::config::from_str_for_test("[model]\nbackend = \"openai\"\nid = \"gpt-chosen\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"k-for-host-a\"\n");
        let said = run(&l, Some(&cfg), &["add", "--backend", "openai", "--id", "vendor/gpt-added", "--window", "8000"]).unwrap();
        assert!(
            said.contains("key:           none; required to run. Set the [providers.openai] key: /model-config in a session, or Settings > Providers on the dashboard"),
            "the add says the model will use a key the operator sent to another host:\n{said}"
        );
    }

    #[test]
    fn an_add_says_when_the_key_travels_in_clear_text_to_a_public_host() {
        let said_for = |tag: &str, base_url: &str| {
            let (l, _root) = layout(&format!("add-clear-text-{tag}"));
            let cfg = crate::config::from_str_for_test(&format!("[providers.openai]\nbase_url = \"{base_url}\"\napi_key = \"a-written-key\"\n"));
            run(&l, Some(&cfg), &["add", "--backend", "openai", "--id", "vendor/model-a", "--window", "8000"]).unwrap()
        };
        for (at, near) in ["http://127.0.0.1:11434/v1", "http://192.168.1.20:8080/v1", "http://inference.local/v1", "https://api.example.com/v1", "http://100.100.7.9:11434/v1", "http://gpu-box:11434/v1", "http://nas.home.arpa/v1", "http://models.internal/v1", "http://models.lan/v1"].into_iter().enumerate() {
            let said = said_for(&format!("near-{at}"), near);
            assert!(!said.contains("clear text"), "the control failed: {near} keeps the key off the open network and the add warned anyway:\n{said}");
        }
        let said = said_for("public", "http://api.example.com/v1");
        assert!(
            said.contains("clear text") && said.contains("api.example.com"),
            "the add sends an API key over plain http to a public host and says nothing:\n{said}"
        );
    }

    #[test]
    fn add_then_list_shows_the_model() {
        let (l, root) = layout("addlist");
        let added = run(
            &l,
            None,
            &["add", "--backend", "zai", "--id", "vendor-prefix/example"],
        )
        .expect("add");
        assert!(added.contains("Added `vendor-prefix/example`"), "{added}");
        assert!(
            added.contains("[model] in config.toml is unset"),
            "adding a manifest with no `[model]` set says nothing about the model \
             not being in use, so an operator who did exactly what the manual says \
             is told it worked and then told there is no default model: {added}"
        );

        let listed = run(&l, None, &["list"]).expect("list");
        assert!(listed.contains("vendor-prefix/example"), "{listed}");
        assert!(
            listed.contains("zai") && listed.contains("openai_compat"),
            "the list must read back the provider that was given and the adapter it \
             speaks: {listed}"
        );
        assert!(listed.starts_with("ID"), "{listed}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_placeholder_window_is_announced_not_hidden() {
        let (l, root) = layout("window");
        let out = run(
            &l,
            None,
            &["add", "--backend", "openrouter", "--id", "a/b"],
        )
        .unwrap();
        assert!(out.contains("placeholder"), "{out}");

        let (l2, root2) = layout("window2");
        let given = run(
            &l2,
            None,
            &[
                "add",
                "--backend",
                "openrouter",
                "--id",
                "a/b",
                "--window",
                "8000",
            ],
        )
        .unwrap();
        assert!(!given.contains("placeholder"), "{given}");
        assert!(given.contains("8000"), "{given}");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&root2);
    }

    #[test]
    fn a_window_of_zero_is_refused_on_add_as_it_is_on_edit() {
        let (l, root) = layout("window-zero");
        let added = run(&l, None, &["add", "--backend", "openrouter", "--id", "a/b", "--window", "0"]).map_err(|f| f.to_string());
        let control = run(&l, None, &["add", "--backend", "openrouter", "--id", "c/d", "--window", "8000"]).map_err(|f| f.to_string());
        let edited = run(&l, None, &["edit", "c/d", "--window", "0"]).map_err(|f| f.to_string());
        let (found, _) = store::scan(&l.models());
        let _ = std::fs::remove_dir_all(&root);
        assert!(control.is_ok(), "the control failed: a window of 8000 was refused: {control:?}");
        assert!(edited.as_ref().is_err_and(|why| why.contains("not a token count")), "the control failed: edit did not refuse a window of 0 as no token count: {edited:?}");
        assert!(added.as_ref().is_err_and(|why| why.contains("not a token count")), "add accepted a window of 0 that edit refuses: {added:?}");
        assert!(!found.iter().any(|e| e.manifest.id == "a/b"), "a manifest with a window of 0 was written");
    }

    #[test]
    fn the_command_a_placeholder_window_names_is_one_that_sets_it() {
        let (l, root) = layout("window-remedy");
        let out = run(&l, None, &["add", "--backend", "openrouter", "--id", "a/b"]).unwrap();
        let named = out
            .split('`')
            .find(|part| part.starts_with("resolute models ") && part.contains("--window"))
            .unwrap_or_else(|| panic!("the placeholder notice names no command that sets the window: {out}"))
            .to_string();
        let words: Vec<String> = named
            .split_whitespace()
            .skip(2)
            .map(|word| if word == "<tokens>" { "64000".to_string() } else { word.to_string() })
            .collect();
        let args: Vec<&str> = words.iter().map(String::as_str).collect();
        let followed = run(&l, None, &args);
        let (found, _) = store::scan(&l.models());
        let window = found.iter().find(|e| e.manifest.id == "a/b").map(|e| e.manifest.window);
        let _ = std::fs::remove_dir_all(&root);
        assert!(followed.is_ok(), "`{named}` was named and following it failed: {:?}", followed.map_err(|f| f.to_string()));
        assert_eq!(window, Some(64_000), "following `{named}` did not set the window");
    }

    #[test]
    fn adding_the_same_id_twice_is_refused_because_the_class_is_frozen() {
        let (l, root) = layout("twice");
        run(
            &l,
            None,
            &["add", "--backend", "openrouter", "--id", "a/b"],
        )
        .unwrap();
        let err = run(
            &l,
            None,
            &["add", "--backend", "openrouter", "--id", "a/b"],
        )
        .unwrap_err();
        assert!(err.message.contains("already configured"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_explicit_license_class_suppresses_the_override_prompt() {
        let (l, root) = layout("class");
        let bare = run(
            &l,
            None,
            &["add", "--backend", "openrouter", "--id", "a/b"],
        )
        .unwrap();
        assert!(bare.contains("not on the license list built into Resolute"), "{bare}");

        let (l2, root2) = layout("class2");
        let chosen = run(
            &l2,
            None,
            &[
                "add",
                "--backend",
                "openrouter",
                "--id",
                "a/b",
                "--license-class",
                "own",
            ],
        )
        .unwrap();
        assert!(!chosen.contains("not on the license list built into Resolute"), "{chosen}");
        assert!(chosen.contains("own"), "{chosen}");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&root2);
    }

    #[test]
    fn the_adapter_vocabulary_is_refused_and_the_provider_names_are_offered() {
        let (l, root) = layout("adapter");
        let only_adapters: Vec<&str> = crate::gateway::ALL_ADAPTERS
            .iter()
            .map(|adapter| adapter.as_str())
            .filter(|name| crate::cli::providers::find(name).is_none())
            .collect();
        assert!(
            only_adapters.len() >= 2,
            "the walk has nothing to refuse: {only_adapters:?}"
        );
        for adapter in only_adapters {
            let err = run(&l, None, &["add", "--backend", adapter, "--id", "a/b"]).unwrap_err();
            assert!(
                err.message.contains("is not a provider"),
                "an adapter name was taken as a provider: {err}"
            );
            for provider in crate::cli::providers::PROVIDERS {
                assert!(
                    err.message.contains(provider.key),
                    "the refusal does not offer `{}`: {err}",
                    provider.key
                );
            }
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn every_provider_key_is_accepted_and_writes_the_adapter_it_speaks() {
        for provider in crate::cli::providers::PROVIDERS {
            let (l, root) = layout(&format!("provider-{}", provider.key));
            run(
                &l,
                None,
                &["add", "--backend", provider.key, "--id", "a/b"],
            )
            .unwrap_or_else(|err| panic!("`{}` was refused: {err}", provider.key));
            let (found, faults) = store::scan(&l.models());
            assert!(faults.is_empty(), "{faults:?}");
            assert_eq!(found[0].manifest.backend, provider.adapter.as_str());
            assert_eq!(found[0].manifest.config_key, provider.key);
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn a_misspelled_flag_is_refused_with_the_nearest_one_and_writes_nothing() {
        let (l, root) = layout("misspelled");
        let err = run(
            &l,
            None,
            &[
                "add",
                "--nmae",
                "typo",
                "--backend",
                "openrouter",
                "--id",
                "a/b",
            ],
        )
        .unwrap_err();
        assert!(err.message.contains("--nmae"), "{err}");
        assert!(err.message.contains("--name"), "{err}");
        assert!(
            run(&l, None, &["list"])
                .unwrap()
                .contains("No models configured"),
            "a refused flag still wrote a manifest"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_reader_takes_no_flags_and_says_so() {
        let (l, root) = layout("noflags");
        run(&l, None, &["add", "--backend", "openrouter", "--id", "a/b"]).unwrap();
        for command in [
            vec!["list", "--nmae", "typo"],
            vec!["show", "a/b", "--nmae", "typo"],
            vec!["remove", "a/b", "--nmae", "typo"],
        ] {
            let err = run(&l, None, &command).unwrap_err();
            assert!(err.message.contains("takes no flags"), "{err}");
            assert!(err.message.contains("--nmae"), "{err}");
        }
        assert!(
            run(&l, None, &["list"]).unwrap().contains("a/b"),
            "a refused reader removed the model"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_refused_instruction_tier_names_the_ones_it_takes() {
        let (l, root) = layout("tier");
        let err = run(
            &l,
            None,
            &[
                "add",
                "--backend",
                "openrouter",
                "--id",
                "a/b",
                "--instruction-tier",
                "highest",
            ],
        )
        .unwrap_err();
        assert!(err.message.contains("highest"), "{err}");
        for tier in crate::gateway::manifest::ALL_TIERS {
            assert!(err.message.contains(tier.as_str()), "{err}");
        }

        run(&l, None, &["add", "--backend", "openrouter", "--id", "a/b"]).unwrap();
        let refused = run(&l, None, &["edit", "a/b", "--instruction-tier", "highest"]).unwrap_err();
        assert!(refused.message.contains("highest"), "{refused}");
        for tier in crate::gateway::manifest::ALL_TIERS {
            assert!(refused.message.contains(tier.as_str()), "{refused}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_provider_with_no_endpoint_of_its_own_names_the_key_to_set() {
        let (l, root) = layout("endpoint");
        let out = run(&l, None, &["add", "--backend", "custom", "--id", "a/b"]).unwrap();
        assert!(out.contains("providers.custom.base_url"), "{out}");
        assert!(
            out.contains(crate::gateway::AdapterId::OpenAiCompat.as_str()),
            "the notice does not say which adapter turns go through: {out}"
        );

        let (l2, root2) = layout("endpoint-control");
        let shipped = run(&l2, None, &["add", "--backend", "openrouter", "--id", "a/b"]).unwrap();
        assert!(
            !shipped.contains("base_url"),
            "a provider that ships an address was still told to configure one: {shipped}"
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&root2);
    }

    #[test]
    fn config_key_defaults_to_the_provider_not_the_model_id_prefix() {
        let (l, root) = layout("cfgkey");
        let out = run(
            &l,
            None,
            &["add", "--backend", "zai", "--id", "vendor-prefix/example"],
        )
        .unwrap();
        assert!(out.contains("[providers.zai]"), "{out}");
        assert!(
            !out.contains("[providers.vendor-prefix]"),
            "the config key must name the provider's table: {out}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn remove_then_list_is_empty_again() {
        let (l, root) = layout("remove");
        run(
            &l,
            None,
            &["add", "--backend", "openrouter", "--id", "a/b"],
        )
        .unwrap();
        run(&l, None, &["remove", "a/b"]).unwrap();
        assert!(
            run(&l, None, &["list"])
                .unwrap()
                .contains("No models configured")
        );
        assert!(run(&l, None, &["remove", "a/b"]).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_instruction_tier_set_by_edit_is_the_one_the_session_renders_at() {
        use crate::context::fragments::Profile;
        let (l, root) = layout("edittier");
        run(&l, None, &["add", "--backend", "openrouter", "--id", "a/b"]).expect("add");
        let installed = || store::scan(&l.models()).0;
        let before = crate::context::load::profile_for_model(&l, "a/b", &installed());
        assert_eq!(before, Profile::Full, "the fixture model already renders compact");

        run(&l, None, &["edit", "a/b", "--instruction-tier", "low"]).expect("edit");
        assert_eq!(
            crate::context::load::profile_for_model(&l, "a/b", &installed()),
            Profile::Compact,
            "the tier the operator set is recorded and the session renders at the \
             model's own tier anyway"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn editing_the_license_class_is_refused_with_the_reason_rather_than_ignored() {
        let (l, root) = layout("editlicense");
        run(
            &l,
            None,
            &["add", "--backend", "openrouter", "--id", "a/b"],
        )
        .expect("add");
        let err = run(
            &l,
            None,
            &[
                "edit",
                "a/b",
                "--instruction-tier",
                "high",
                "--license-class",
                "own",
            ],
        )
        .unwrap_err();
        assert!(
            err.message.contains("cannot be changed mid-session"),
            "the refusal does not say why: {err}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn control_editing_only_the_instruction_tier_still_works() {
        let (l, root) = layout("editlicensecontrol");
        run(
            &l,
            None,
            &["add", "--backend", "openrouter", "--id", "a/b"],
        )
        .expect("add");
        run(&l, None, &["edit", "a/b", "--instruction-tier", "high"]).expect("edit");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn edit_writes_the_override_file_and_warns() {
        let (l, root) = layout("edit");
        run(
            &l,
            None,
            &["add", "--backend", "openrouter", "--id", "a/b"],
        )
        .unwrap();
        let out = run(&l, None, &["edit", "a/b", "--instruction-tier", "high"]).unwrap();
        assert!(out.contains("overridden"), "{out}");

        let (overrides, _) = registry::Overrides::load(&l);
        let (after, source) = registry::resolve("a/b", &overrides);
        assert_eq!(after.instruction_tier, InstructionTier::High);
        assert_eq!(source, registry::Source::UserOverride);

        assert_eq!(after.license_class, LicenseClass::Proprietary);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn list_shows_the_tier_in_force_not_the_one_frozen_at_add_time() {
        let (l, root) = layout("efftier");
        run(
            &l,
            None,
            &["add", "--backend", "openrouter", "--id", "a/b"],
        )
        .unwrap();
        assert!(
            run(&l, None, &["list"]).unwrap().contains("medium"),
            "add should freeze the fail-safe default"
        );

        run(&l, None, &["edit", "a/b", "--instruction-tier", "high"]).unwrap();
        let listed = run(&l, None, &["list"]).unwrap();
        assert!(
            listed.contains("high") && !listed.contains("medium"),
            "the override must win in the list: {listed}"
        );
        assert!(
            run(&l, None, &["show", "a/b"])
                .unwrap()
                .contains("In force"),
            "show prints the file, so the override has to be called out"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn editing_twice_updates_rather_than_appends() {
        let (l, root) = layout("edit2");
        run(
            &l,
            None,
            &["add", "--backend", "openrouter", "--id", "a/b"],
        )
        .unwrap();
        run(&l, None, &["edit", "a/b", "--instruction-tier", "high"]).unwrap();
        run(&l, None, &["edit", "a/b", "--instruction-tier", "low"]).unwrap();
        let body = std::fs::read_to_string(l.license_overrides()).unwrap();
        assert_eq!(body.matches("[[model]]").count(), 1, "{body}");
        let (overrides, _) = registry::Overrides::load(&l);
        assert_eq!(
            registry::resolve("a/b", &overrides).0.instruction_tier,
            InstructionTier::Low
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn editing_an_unconfigured_model_is_refused() {
        let (l, root) = layout("editmissing");
        let err = run(&l, None, &["edit", "ghost/x", "--instruction-tier", "high"]).unwrap_err();
        assert!(err.message.contains("no model"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_traversing_id_cannot_write_outside_the_models_root() {
        let (l, root) = layout("traverse");
        let err = run(
            &l,
            None,
            &["add", "--backend", "openrouter", "--id", "../../evil"],
        )
        .unwrap_err();
        assert!(err.message.contains("not a usable model id"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn configured_model_reads_finish_on_a_fifo() {
        crate::storage::atomic::regular_file_tests::check_outcome(br#"[model]
id = "sample"
"#, |path, fifo| {
            let layout = Layout::at(path.parent().unwrap().join("data"));
            assert_eq!(a_model_this_machine_has(&layout, path, "sample"), !fifo);
        });
    }

    #[test]
    fn model_window_edits_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"", |path| {
            crate::storage::atomic::regular_file_tests::relocated(path, &path.parent().unwrap().join("manifest.toml"), || set_manifest_window(path.parent().unwrap(), "sample", 4096).map(|_| ()).map_err(|why| why.to_string()))
        });
    }
}
