use std::path::Path;

use serde_json::{Value, json};

use crate::config::edit::Setting;
use crate::refusal::Refusal;

pub fn setting_for(key: &str, raw: &str) -> Setting {
    if matches!(
        super::settings_input::scalar_setting_type(key),
        Some(crate::config::schema::Ty::Str | crate::config::schema::Ty::Enum(_))
    ) {
        return Setting::Str(raw.to_string());
    }
    if matches!(super::settings_input::scalar_setting_type(key), Some(crate::config::schema::Ty::Float))
        && let Ok(value) = raw.parse::<f64>() { return Setting::Float(value); }
    parse_setting(raw)
}

pub fn parse_setting(raw: &str) -> Setting {
    match raw {
        "true" => return Setting::Bool(true),
        "false" => return Setting::Bool(false),
        _ => {}
    }
    if let Ok(n) = raw.parse::<i64>() {
        return Setting::Int(n);
    }
    Setting::Str(raw.to_string())
}

pub fn a_saved_allow_still_asks_for_the_password(pattern: &str) -> bool {
    crate::sandbox::catastrophic::catastrophic_posture_needs_password(pattern)
}

pub fn no_setting_skips_the_password(pattern: &str) -> String {
    let why = match pattern {
        "Recursive delete home" => "Deleting or moving your home folder takes your keys, mail and settings with it, so Rebel Mode always asks for your user password first when it reads a command as doing that.",
        _ => "It cannot be undone, so Rebel Mode always asks for your user password first when it reads a command as doing that.",
    };
    format!("No setting lets Rebel Mode run a command it reads as `{pattern}` without your user password. {why} Choose `confirm` to be asked for the password each time, or `blocked` to refuse it even in Rebel Mode. Nothing was saved.")
}

pub fn validate_setting_write(home: &Path, key: &str, raw: &str) -> Result<(), Refusal> {
    if raw.trim().eq_ignore_ascii_case("allow")
        && let Some(pattern) = crate::sandbox::catastrophic::hard_blocked_names()
            .into_iter()
            .filter(|pattern| a_saved_allow_still_asks_for_the_password(pattern))
            .find(|pattern| crate::sandbox::catastrophic::posture_key(pattern) == key)
    {
        return Err(Refusal::of_the_caller(no_setting_skips_the_password(pattern)));
    }
    if a_backup_setting(key) {
        return Err(Refusal::of_the_caller(BACKUP_SETTINGS_NEED_THE_PASSWORD));
    }
    if key == "mcp_server.allow_plain" && raw == "true" {
        return Err(Refusal::of_the_caller(format!("Plain MCP access needs the owner's deliberate confirmation of the network-exposure warning. Use the MCP plain-connection control. {}", crate::mcp::admission::MANUAL)));
    }
    if key == "mcp_server.network_enabled" && raw == "true" {
        let config = crate::config::load_for_the_daemon(home).map_err(|why| Refusal::of_the_caller(format!("{why}. Run resolute config check and repair the owner configuration before retrying. {}", crate::mcp::admission::MANUAL)))?;
        let mut settings = crate::mcp::provider::Settings::from_config(&config, &crate::storage::Layout::at(home));
        settings.network_enabled = true;
        if !settings.serves(crate::mcp::Transport::SseHttp) && !settings.serves(crate::mcp::Transport::WebSocket) {
            return Err(Refusal::of_the_caller(format!("Add sse or websocket to mcp_server.transports before enabling network access. {}", crate::mcp::admission::MANUAL)));
        }
        crate::mcp::network::transport(&settings).map_err(Refusal::of_the_caller)?;
    }
    if key == "mcp_server.slots" {
        let raw = if raw.trim().is_empty() { "32" } else { raw };
        let slots = raw.parse::<usize>().ok().filter(|slots| [32, 40, 48, 56, 64].contains(slots)).ok_or_else(|| Refusal::of_the_caller(format!("MCP places must be 32, 40, 48, 56 or 64. {}", crate::mcp::admission::MANUAL)))?;
        crate::mcp::admission::Admission::load(home).capacity(slots).map_err(Refusal::of_the_caller)?;
    }
    if key == crate::mcp::limits::RETIRED_TOOLS_PER_SERVER_KEY {
        return Err(Refusal::of_the_caller(crate::mcp::limits::retired_tools_per_server_refusal()));
    }
    super::settings_input::operator_value_refusal(key, raw, false)?;
    if let Some(refused) = super::settings_input::a_provider_nobody_added(home, key) {
        return Err(refused);
    }
    if !crate::config::schema::is_declared(key) {
        return Err(Refusal::of_the_caller(format!(
            "`{key}` is not a configuration key, and the loader drops keys it does not \
             declare - so writing it would report success and change nothing. \
             `resolute config defaults` lists every key."
        )));
    }
    let leaf = key.rsplit('.').next().unwrap_or(key);
    if crate::config::is_a_secret(key, leaf) {
        return Err(Refusal::of_the_caller(format!(
            "`{key}` is a credential and does not belong in config.toml, which Resolute \
             keeps free of the credentials it writes so it can go into a bug report. {} That \
             writes the value to {} at \
             0600 and leaves a `secrets:` reference here.",
            where_a_credential_goes(key),
            crate::config::secrets_file_for(home).display()
        )));
    }
    if !raw.trim().is_empty()
        && let Some(ty) = super::settings_input::scalar_setting_type(key)
        && let Some(why) = refuses_the_shape(ty, raw, &setting_for(key, raw))
    {
        return Err(Refusal::of_the_caller(format!(
            "`{key}` {why}. Nothing was saved."
        )));
    }
    if let Some(offered) = crate::config::schema::choices(key)
        && !raw.trim().is_empty()
        && !offered.contains(&raw)
    {
        return Err(Refusal::of_the_caller(format!(
            "`{key}` takes one of {}, and the loader drops a value outside that list \
             - so writing `{raw}` would report success and change nothing.",
            offered.join(", ")
        )));
    }
    if !raw.trim().is_empty() && super::settings_input::scalar_setting_type(key).is_none()
        && !(key.starts_with("providers.") && key.ends_with(".base_url")) {
        return Err(Refusal::of_the_caller(format!("`{key}` belongs to structured configuration. Edit its TOML table or use its dedicated command; this scalar editor cannot validate it. Nothing was saved.")));
    }
    Ok(())
}

pub fn write_where_it_belongs(layout: &crate::storage::Layout, config_path: &Path, key: &str, raw: &str) -> Result<Value, Refusal> {
    let system = Path::new(crate::config::load::SYSTEM_DIR).join(crate::config::load::CONFIG_FILE);
    if !raw.trim().is_empty()
        && config_path != system
        && let Some(because) = crate::config::read_from_the_system_layer_only(key)
    {
        return Err(Refusal::of_the_caller(format!(
            "`{key}` is read from the system configuration only, because {because}, so a value \
             saved here would be dropped at every load. Set it in {}. Nothing was saved. \
             Manual: Configuration.",
            system.display()
        )));
    }
    if key == "default_mode" && !raw.trim().is_empty() && !raw.eq_ignore_ascii_case("none")
        && !crate::context::load::modes(layout).iter().any(|mode| mode.name == raw) {
        return Err(Refusal::of_the_caller("`default_mode` requires the name of a mode this build offers, or none. Run `resolute mode list` to see them. Nothing was saved."));
    }
    if key == crate::cli::models::STARTING_MODEL_KEY
        && !raw.trim().is_empty()
        && !crate::cli::models::a_model_this_machine_has(layout, config_path, raw)
    {
        return Err(Refusal::of_the_caller(format!(
            "`{key}` names the model sessions start on, and `{raw}` is not one this machine \
             has: neither in `resolute models list` nor the one `[model]` describes. \
             Nothing was saved."
        )));
    }
    let mut answer = if super::mail_config::accepts_mail_field(key) {
        super::mail_config::keep_mail_field(layout.root(), &layout.secrets(), key, raw, false)?
    } else {
        write(config_path, key, raw)?
    };
    if answer.get("written_to").and_then(Value::as_str).is_none_or(str::is_empty) {
        return Err(Refusal::of_the_daemon(format!(
            "`{key}` was written and the writer did not say where, so nothing can \
             tell you which file changed. Nothing here rebuilt a destination the \
             writer did not choose."
        )));
    }
    answer["key"] = json!(key);
    answer["daemon_restart"] = json!(read_when_the_daemon_starts(key));
    Ok(answer)
}

pub const BACKUP_SETTINGS_NEED_THE_PASSWORD: &str = "Backup settings need the user password. Use the Backups page or `resolute backup enable` and `resolute backup disable`. Nothing was saved.";

pub fn a_backup_setting(key: &str) -> bool {
    key == "backup" || key.starts_with("backup.")
}

pub fn set_from_the_page(layout: &crate::storage::Layout, key: &str, raw: &str, from: &str) -> Result<Value, Refusal> {
    let answer = write_where_it_belongs(layout, &layout.config(), key, raw)?;
    let unkept = crate::security::trust_log::note_a_setting(
        layout,
        key,
        &match (raw.trim().is_empty(), crate::security::trust_log::value_as_logged(layout, key, raw)) {
            (true, _) => format!("was unset {from}"),
            (false, Some(shown)) => format!("was set to `{shown}` {from}"),
            (false, None) => format!("was set {from}"),
        },
    );
    crate::security::trust_log::tell_whoever_acted_if_unkept(unkept);
    Ok(answer)
}

pub fn set_list_from_the_page(layout: &crate::storage::Layout, key: &str, values: &[String], from: &str) -> Result<Value, Refusal> {
    if !["platforms.allowed_chat_ids", "platforms.allowed_user_ids"].contains(&key) {
        return Err(Refusal::of_the_caller(format!("`{key}` cannot be saved through the platform list editor. Use the setting's own control. Nothing was saved.")));
    }
    if !matches!(crate::config::schema::declared_type(key), Some(crate::config::schema::Ty::StrArray)) {
        return Err(Refusal::of_the_daemon(format!("`{key}` no longer declares a string list. The operator must update the list editor to match the schema before saving. Nothing was saved.")));
    }
    if values.len() > 1024 {
        return Err(Refusal::of_the_caller("The platform list exceeds 1024 entries. The operator must remove rows and save again. Nothing was saved."));
    }
    let values = values.iter().enumerate().map(|(index, value)| {
        super::settings_input::operator_value_refusal(key, value, false).map_err(|why| Refusal::of_the_caller(format!("List value \"{}\": {}", value.escape_debug(), why.told())))?;
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Err(Refusal::of_the_caller(format!("List row {} is empty. The operator must enter a value or remove that row and save again. Nothing was saved.", index + 1)));
        }
        super::settings_input::operator_value_refusal(key, trimmed, false).map_err(|why| Refusal::of_the_caller(format!("List value \"{}\": {}", value.escape_debug(), why.told())))?;
        Ok(trimmed.to_string())
    }).collect::<Result<Vec<_>, Refusal>>()?;
    let path = layout.config();
    crate::config::edit::set(&path, key, Setting::StrArray(values.clone())).map_err(|err| edit_refusal(&path, err))?;
    let shown: Vec<String> = values.iter().map(|value| crate::security::trust_log::value_as_logged(layout, key, value).unwrap_or_else(|| "[redacted]".into())).collect();
    let shown = serde_json::to_string(&shown).unwrap_or_default();
    let unkept = crate::security::trust_log::note_a_setting(layout, key, &format!("was set to {shown} {from}"));
    crate::security::trust_log::tell_whoever_acted_if_unkept(unkept);
    Ok(json!({"key": key, "values": values, "value": values, "cleared": false, "written_to": path.display().to_string(), "daemon_restart": read_when_the_daemon_starts(key)}))
}

pub fn keys_a_project_may_set() -> Vec<String> {
    use crate::config::schema::{PROJECT_LAYER, PROJECT_LAYER_LEAVES, Ty, declared_type};
    let mut keys = Vec::new();
    for rule in PROJECT_LAYER.iter().filter(|rule| rule.refusal.is_none()) {
        match declared_type(rule.key) {
            Some(Ty::Table(inner)) => {
                for field in inner.iter().filter(|field| a_scalar(&field.ty)) {
                    let key = format!("{}.{}", rule.key, field.key);
                    if !PROJECT_LAYER_LEAVES.iter().any(|(held, _)| *held == key) {
                        keys.push(key);
                    }
                }
            }
            Some(ty) if a_scalar(ty) => keys.push(rule.key.to_string()),
            _ => {}
        }
    }
    keys
}

fn a_scalar(ty: &crate::config::schema::Ty) -> bool {
    use crate::config::schema::Ty;
    !matches!(ty, Ty::Table(_) | Ty::MapOf(_) | Ty::Free | Ty::StrArray | Ty::IntArray)
}

fn a_project_may_set(key: &str) -> Result<(), Refusal> {
    let root = key.split('.').next().unwrap_or(key);
    let refusal = crate::config::schema::project_layer_refusal(root).or_else(|| {
        crate::config::schema::PROJECT_LAYER_LEAVES
            .iter()
            .find(|(held, _)| *held == key)
            .map(|(_, why)| *why)
    });
    match refusal {
        Some(why) => Err(Refusal::of_the_caller(format!(
            "`{key}` is not a project's to set: {why}. Set it in your own configuration instead. \
             Nothing was saved. Manual: Configuration."
        ))),
        None if crate::config::schema::declared_type(key).is_none() => Err(Refusal::of_the_caller(format!(
            "`{key}` is not a setting this build declares. Nothing was saved."
        ))),
        None => Ok(()),
    }
}

pub fn project_config_path(root: &Path) -> Result<std::path::PathBuf, Refusal> {
    let dir = root.join(crate::reporting::PROJECT_SUBDIR);
    let path = dir.join("config.toml");
    for held in [&dir, &path] {
        if std::fs::symlink_metadata(held).is_ok_and(|found| found.file_type().is_symlink()) {
            return Err(Refusal::of_the_caller(format!(
                "{} is a symbolic link, and a project's settings are written only in its own folder. \
                 The operator reviews and moves the link aside before restoring an ordinary settings folder/file. Nothing was saved.",
                held.display()
            )));
        }
    }
    Ok(path)
}

pub fn project_values(root: &Path) -> Result<Value, Refusal> {
    project_values_checked(root, || {})
}

fn project_values_checked(root: &Path, checked: impl FnOnce()) -> Result<Value, Refusal> {
    let path = project_config_path(root)?;
    use std::os::unix::fs::OpenOptionsExt;
    use std::io::Read;
    let folder = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC).open(root)
        .map_err(|err| project_io_refusal(root, &err, false))?;
    let directory = match crate::config::edit::open_relative(&folder, c".resolute", libc::O_RDONLY | libc::O_DIRECTORY, 0) {
        Ok(directory) => Some(directory),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(project_io_refusal(&root.join(".resolute"), &err, false)),
    };
    let mut file = match directory.as_ref() {
        Some(directory) => match crate::config::edit::open_relative(directory, c"config.toml", libc::O_RDONLY | libc::O_NONBLOCK, 0) {
            Ok(file) => {
                if !file.metadata().is_ok_and(|metadata| metadata.is_file()) { return Err(Refusal::of_the_caller(format!("{} is not a regular file, so the project's settings were not read. Move it aside and set the project's settings again.", path.display()))); }
                Some(file)
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => return Err(project_io_refusal(&path, &err, false)),
        },
        None => None,
    };
    checked();
    let mut diags = crate::config::diag::Diagnostics::new();
    let table = match file.as_mut() {
        Some(file) => {
            let mut text = String::new();
            file.take(crate::config::load::CONFIG_FILE_MOST + 1).read_to_string(&mut text).map_err(|err| project_io_refusal(&path, &err, false))?;
            if text.len() as u64 > crate::config::load::CONFIG_FILE_MOST {
                return Err(Refusal::of_the_caller(format!("{} is larger than {} bytes, so the project's settings were not read. Move it aside and set the project's settings again.", path.display(), crate::config::load::CONFIG_FILE_MOST)));
            }
            crate::config::load::parse_str(crate::config::value::Layer::Project, &path, &text, &mut diags)
                .map(|parsed| parsed.table)
                .ok_or_else(|| Refusal::of_the_caller(format!("{} does not read as settings. Fix it by hand, or move it aside and set the project's settings again.", path.display())))?
        }
        None => Default::default(),
    };
    Ok(json!(keys_a_project_may_set()
        .iter()
        .map(|key| json!({
            "key": key,
            "value": crate::config::value::get(&table, key).map(|entry| rendered(&entry.node)),
        }))
        .collect::<Vec<_>>()))
}

#[cfg(test)]
std::thread_local! { static BEFORE_PROJECT_WRITE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) }; }

fn project_io_refusal(path: &Path, error: &std::io::Error, is_link: bool) -> Refusal {
    let remedy = if is_link {
        "The operator reviews and moves the link aside, then restores an ordinary project settings folder/file. Resolute will not follow it."
    } else if error.kind() == std::io::ErrorKind::PermissionDenied {
        "The operator restores the daemon account's access to the named path and its parent directory before retrying."
    } else if error.raw_os_error() == Some(libc::EROFS) {
        "The operator restores a writable project filesystem or chooses a writable project before retrying."
    } else if matches!(error.raw_os_error(), Some(libc::ENOSPC) | Some(libc::EDQUOT)) {
        "The operator restores free disk space, inode reserve or quota on the project filesystem outside this session before retrying."
    } else {
        "The operator preserves the diagnostic and checks the named path. If the cause is unclear, report it to the Resolute maintainer before retrying."
    };
    let said = format!("Project settings at {} could not be accessed: {error}. {remedy} Inspect the saved settings before repeating the change; this failure does not establish which writes reached disk.", path.display());
    if is_link || error.kind() == std::io::ErrorKind::PermissionDenied || matches!(error.raw_os_error(), Some(libc::EROFS) | Some(libc::ENOSPC) | Some(libc::EDQUOT)) {
        Refusal::of_the_caller(said)
    } else {
        Refusal::undetermined(said)
    }
}

fn project_edit_refusal(path: &Path, error: &crate::config::edit::EditError) -> Refusal {
    Refusal::undetermined(format!("Project settings at {} could not be written: {error}. The operator inspects the current saved settings and the named path's access and storage diagnostic before retrying. If the cause is unclear, report it to the Resolute maintainer. The held-folder boundary remains enforced.", path.display()))
}

pub fn write_to_the_project(layout: &crate::storage::Layout, root: &Path, key: &str, raw: &str) -> Result<Value, Refusal> {
    a_project_may_set(key)?;
    if key == "default_mode" && !raw.trim().is_empty() && !raw.eq_ignore_ascii_case("none")
        && !crate::context::load::modes(layout).iter().any(|mode| mode.name == raw) {
        return Err(Refusal::of_the_caller("`default_mode` requires the name of a mode this build offers, or none. Run `resolute mode list` to see them. Nothing was saved."));
    }
    let path = project_config_path(root)?;
    validate_setting_write(path.parent().unwrap_or(root), key, raw)?;
    let cleared = raw.trim().is_empty();
    if !cleared {
        a_project_layer_keeps(layout, &path, key, raw)?;
    }
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::fd::AsRawFd;
    let folder = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC).open(root)
        .map_err(|err| project_io_refusal(root, &err, false))?;
    // SAFETY: the held folder and constant terminated name remain valid for mkdirat.
    if unsafe { libc::mkdirat(folder.as_raw_fd(), c".resolute".as_ptr(), 0o700) } != 0 {
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(project_io_refusal(&root.join(".resolute"), &err, false));
        }
    }
    let directory = crate::config::edit::open_relative(&folder, c".resolute", libc::O_RDONLY | libc::O_DIRECTORY, 0)
        .map_err(|err| project_io_refusal(&root.join(".resolute"), &err, std::fs::symlink_metadata(root.join(".resolute")).is_ok_and(|meta| meta.file_type().is_symlink())))?;
    #[cfg(test)]
    BEFORE_PROJECT_WRITE.with(|held| { if let Some(run) = held.borrow_mut().take() { run(); } });
    crate::config::edit::edit_project(&directory, key, (!cleared).then(|| setting_for(key, raw)))
        .map_err(|err| project_edit_refusal(&path, &err))?;
    Ok(json!({"key": key, "value": raw, "cleared": cleared, "written_to": path.display().to_string()}))
}

fn a_project_layer_keeps(layout: &crate::storage::Layout, path: &Path, key: &str, raw: &str) -> Result<(), Refusal> {
    let text = crate::config::edit::rendered_alone(key, setting_for(key, raw))
        .map_err(|err| Refusal::of_the_caller(format!("`{key}` cannot be written: {err}. Nothing was saved.")))?;
    let mut diags = crate::config::diag::Diagnostics::new();
    let incoming = crate::config::load::parse_str(crate::config::value::Layer::Project, path, &text, &mut diags)
        .map(|parsed| parsed.table)
        .ok_or_else(|| Refusal::of_the_caller(format!("`{key} = {raw}` does not read as a setting. Nothing was saved.")))?;
    let kept = crate::config::what_a_project_layer_keeps(&crate::config::load::Paths::for_the_daemon(layout.root()), path, incoming);
    match crate::config::value::get(&kept, key) {
        Some(_) => Ok(()),
        None => Err(Refusal::of_the_caller(format!(
            "`{key} = {raw}` is looser than your own setting, and a project may tighten your limits and \
             permissions and never loosen them, so every load would drop it. Set it in your own \
             configuration instead. Nothing was saved. Manual: Configuration."
        ))),
    }
}

pub fn read_when_the_daemon_starts(key: &str) -> bool {
    key != super::space::DISK_FREE_FLOOR_KEY
        && ![super::platforms::CHAT_DAILY_COST_LIMIT, super::platforms::CHAT_MONTHLY_COST_LIMIT, crate::agents::connector::OWNER_CHAT_APPROVALS].contains(&key)
        && (["daemon.", "daemon_log.", "dashboard.", "platforms.", "mcp_server."].iter().any(|read_once| key.starts_with(read_once))
            || ["file_permissions", "agent_runtime.answers_messages", "agent_runtime.multi_agent"].contains(&key))
}

fn edit_refusal(config_path: &Path, err: crate::config::edit::EditError) -> Refusal {
    let message = format!("Cannot write {}: {err}", config_path.display());
    if err.caller_can_fix() { return Refusal::of_the_caller(message); }
    super::operators_file::or_the_daemons(&[config_path], Refusal::of_the_daemon(message))
}

pub fn write(config_path: &Path, key: &str, raw: &str) -> Result<Value, Refusal> {
    validate_setting_write(config_path.parent().unwrap_or(Path::new("")), key, raw)?;
    if key == "mcp_server.allow_plain" && (raw == "false" || raw.trim().is_empty()) {
        crate::mcp::admission::Admission::load(config_path.parent().unwrap_or(Path::new(""))).set_plain_consent(false).map_err(Refusal::of_the_daemon)?;
    }
    if raw.trim().is_empty() {
        crate::config::edit::unset(config_path, key).map_err(|err| edit_refusal(config_path, err))?;
        if key == TIME_ZONE_KEY {
            the_old_offset_goes(config_path)?;
        }
        return Ok(json!({ "key": key, "value": raw, "cleared": true, "written_to": config_path.display().to_string() }));
    }
    crate::config::edit::set(config_path, key, setting_for(key, raw)).map_err(|err| edit_refusal(config_path, err))?;
    if key == TIME_ZONE_KEY {
        the_old_offset_goes(config_path)?;
    }
    Ok(json!({ "key": key, "value": raw, "cleared": false, "written_to": config_path.display().to_string() }))
}

fn the_old_offset_goes(config_path: &Path) -> Result<(), Refusal> {
    crate::config::edit::unset(config_path, UTC_OFFSET_KEY).map_err(|err| {
        Refusal::of_the_daemon(format!("The time zone was saved, but the old offset `{UTC_OFFSET_KEY}` could not be removed from {}: {err}", config_path.display()))
    })
}

pub fn write_secret(
    config_path: &Path,
    secrets_path: &Path,
    key: &str,
    value: &str,
) -> Result<Value, Refusal> {
    super::settings_input::operator_value_refusal(key, value, true)?;
    if let Some(refused) = super::settings_input::a_provider_nobody_added(config_path.parent().unwrap_or(std::path::Path::new("")), key) {
        return Err(refused);
    }
    if !crate::config::schema::is_declared(key) {
        return Err(Refusal::of_the_caller(format!(
            "`{key}` is not a configuration key, and the loader drops keys it does not \
             declare - so writing it would report success and change nothing."
        )));
    }
    let leaf = key.rsplit('.').next().unwrap_or(key);
    if !crate::config::is_a_secret(key, leaf) {
        return Err(Refusal::of_the_caller(format!(
            "`{key}` is not a credential, so it belongs in config.toml where it can be \
             read back and reported. Set it as an ordinary setting."
        )));
    }
    crate::config::edit::set_secret(config_path, secrets_path, key, key, value).map_err(|err| {
        super::operators_file::or_the_daemons(
            &[config_path, secrets_path],
            Refusal::of_the_daemon(format!("{} cannot be written: {err}", secrets_path.display())),
        )
    })?;
    Ok(json!({
        "key": key,
        "stored_in": secrets_path.display().to_string(),
        "daemon_restart": read_when_the_daemon_starts(key),
    }))
}

fn refuses_the_shape(
    ty: &crate::config::schema::Ty,
    raw: &str,
    written: &Setting,
) -> Option<String> {
    use crate::config::schema::Ty;
    let fatal = |expected: &str| {
        Some(format!(
            "takes {expected}, and the loader calls a value of the wrong type fatal - \
             so writing `{raw}` would stop the whole configuration file from loading on \
             the next start, not just this key"
        ))
    };
    match ty {
        Ty::Int {
            min,
            max,
            unlimited_zero,
            ..
        } => {
            let Setting::Int(held) = written else {
                return fatal("a whole number");
            };
            let held = *held;
            if *unlimited_zero && held == 0 {
                return None;
            }
            let bound = match (min, max) {
                (Some(low), _) if held < *low => Some(*low),
                (_, Some(high)) if held > *high => Some(*high),
                _ => None,
            };
            bound.map(|edge| {
                format!(
                    "runs between the bounds it declares, and the loader clamps a value \
                     outside them - so `{raw}` would be read as {edge} and the number \
                     you typed would never be the number in force"
                )
            })
        }
        Ty::Float => (!matches!(written, Setting::Float(value) if value.is_finite()))
            .then(|| fatal("a finite number")).flatten(),
        Ty::Bool => (!matches!(written, Setting::Bool(_)))
            .then(|| fatal("true or false"))
            .flatten(),
        Ty::Enum(choices) => (!choices.contains(&raw)).then(|| format!("requires one of {}; edit this field and save again", choices.join(", "))),
        Ty::Str => (!matches!(written, Setting::Str(_)))
            .then(|| fatal("text"))
            .flatten(),
        Ty::StrArray | Ty::IntArray => Some(format!(
            "holds a list, which this command writes one value at a time and cannot \
             build - so writing `{raw}` would put a single value where the loader \
             expects a list and stop the whole configuration file from loading. Edit \
             the file for a list"
        )),
        Ty::Table(_) | Ty::MapOf(_) | Ty::Free => Some("requires structured TOML; edit the table or use its dedicated command instead of this scalar editor".to_string()),
    }
}

pub const A_CREDENTIAL_IS_KEPT_IN_THE_SECRETS_FILE: &str = "A credential's value is kept out of config.toml: it is written to the secrets file at 0600, and config.toml keeps only a `secrets:` reference to it.";

pub fn where_a_credential_goes(key: &str) -> &'static str {
    if key.starts_with("model.") || key.starts_with("providers.") {
        "Use `/model-config` in a session, or the Providers tab of the dashboard's \
         settings."
    } else {
        "Set it in the dashboard's settings, on the Configurations tab."
    }
}

pub fn values(config: Option<&crate::config::Config>, keys: &[String]) -> Value {
    let redactor = crate::sandbox::redaction::from_config(config);
    json!(
        keys.iter()
            .map(|key| {
                let declared = crate::config::schema::is_declared(key);
                let leaf = key.rsplit('.').next().unwrap_or(key);
                let held = config
                    .filter(|_| declared)
                    .and_then(|config| config.get(key))
                    .map(|entry| match entry.node {
                        crate::config::value::Node::Table(_) => Value::Null,
                        _ => crate::config::displayed_value(key, leaf, entry, &redactor),
                    });
                let set = config
                    .filter(|_| declared)
                    .is_some_and(|config| config.written_in_a_layer(key).is_some());
                if crate::config::is_a_secret(key, leaf) {
                    return json!({
                        "key": key,
                        "declared": declared,
                        "value": Value::Null,
                        "secret": true,
                        "held": held.is_some_and(is_something),
                        "set": set,
                    });
                }
                let mut row = json!({
                    "key": key,
                    "declared": declared,
                    "value": held,
                    "secret": false,
                    "set": set,
                });
                if key == TIME_ZONE_KEY {
                    row["in_effect"] = json!(operator_zone(config).name);
                }
                row
            })
            .collect::<Vec<_>>()
    )
}

pub const WITHHELD_BELOW_ADMIN: &str = "Admin sees this value: a server's command, arguments, environment and address can hold a credential under any name. The manual explains device levels under \"When a device needs a higher level\".";

fn only_admin_reads(key: &str) -> bool {
    let parts: Vec<&str> = key.split('.').collect();
    matches!(parts.as_slice(), ["mcp", "servers", _, rest @ ..] if rest.first().is_some_and(|field| matches!(*field, "env" | "args" | "command" | "url")))
}

pub fn withhold_what_only_admin_reads(rows: &mut [Value]) {
    for row in rows.iter_mut() {
        if row["key"].as_str().is_some_and(only_admin_reads) {
            row["value"] = Value::Null;
            row["withheld"] = json!(WITHHELD_BELOW_ADMIN);
        }
    }
}

fn is_something(value: Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(text) => !text.trim().is_empty(),
        _ => true,
    }
}

fn rendered(node: &crate::config::value::Node) -> Value {
    use crate::config::value::{Node, Scalar};
    match node {
        Node::Scalar(Scalar::String(text)) => json!(text),
        Node::Scalar(Scalar::Integer(n)) => json!(n),
        Node::Scalar(Scalar::Float(n)) => json!(n),
        Node::Scalar(Scalar::Boolean(b)) => json!(b),
        Node::Scalar(Scalar::Datetime(text)) => json!(text),
        Node::Array(items) => json!(items.iter().map(rendered).collect::<Vec<_>>()),
        Node::Table(_) => Value::Null,
    }
}

pub const AGENT_NAME_KEY: &str = "operator.agent_name";
pub const NAME_KEY: &str = "operator.name";
pub const UTC_OFFSET_KEY: &str = "operator.utc_offset";
pub const EMAIL_KEY: &str = "operator.email";

fn plain_text<'a>(config: &'a crate::config::Config, key: &str) -> Option<&'a str> {
    config
        .get(key)
        .and_then(|entry| entry.node.as_str())
        .map(str::trim)
        .filter(|said| !said.is_empty())
}

pub fn operator_email_is_set(config: &crate::config::Config) -> bool {
    plain_text(config, EMAIL_KEY).is_some()
}

pub fn operator_utc_offset(config: &crate::config::Config) -> Option<String> {
    let held = config
        .written_in_a_layer(UTC_OFFSET_KEY)
        .and_then(|entry| entry.node.as_str())
        .map(str::trim)
        .filter(|said| !said.is_empty())?;
    crate::config::schema::UTC_OFFSETS
        .iter()
        .find(|offered| **offered == held)
        .map(|offered| (*offered).to_string())
}

pub const TIME_ZONE_KEY: &str = "operator.time_zone";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneSource {
    Chosen,
    OldOffset,
    Machine,
    MachineUnreadable,
}

#[derive(Clone, Debug)]
pub struct OperatorZone {
    pub zone: jiff::tz::TimeZone,
    pub name: String,
    pub source: ZoneSource,
}

impl OperatorZone {
    pub fn offset_now(&self) -> String {
        let seconds = self.zone.to_offset(jiff::Timestamp::now()).seconds();
        let sign = if seconds < 0 { '-' } else { '+' };
        let seconds = seconds.unsigned_abs();
        format!("UTC{sign}{:02}:{:02}", seconds / 3600, (seconds % 3600) / 60)
    }
}

pub fn named_zone(raw: &str) -> Option<jiff::tz::TimeZone> {
    let zone = jiff::tz::TimeZone::get(raw.trim()).ok()?;
    zone.iana_name().is_some().then_some(zone)
}

pub fn machine_zone() -> OperatorZone {
    match jiff::tz::TimeZone::try_system().ok().filter(|zone| zone.iana_name().is_some()) {
        Some(zone) => OperatorZone { name: zone.iana_name().filter(|name| !matches!(*name, "Etc/UTC" | "Etc/UCT" | "Etc/Universal" | "Etc/Zulu" | "UCT" | "Universal" | "Zulu" | "Etc/GMT" | "GMT")).unwrap_or("UTC").to_string(), zone, source: ZoneSource::Machine },
        None => OperatorZone { zone: jiff::tz::TimeZone::UTC, name: "UTC".to_string(), source: ZoneSource::MachineUnreadable },
    }
}

pub fn operator_zone(config: Option<&crate::config::Config>) -> OperatorZone {
    if let Some(config) = config {
        if let Some(zone) = plain_text(config, TIME_ZONE_KEY).and_then(named_zone) {
            return OperatorZone { name: zone.iana_name().unwrap_or("UTC").to_string(), zone, source: ZoneSource::Chosen };
        }
        if let Some(offset) = operator_utc_offset(config)
            && let Some(seconds) = crate::agents::scheduler::offset_seconds(&offset)
            && let Ok(fixed) = jiff::tz::Offset::from_seconds(seconds as i32)
        {
            return OperatorZone { zone: jiff::tz::TimeZone::fixed(fixed), name: offset, source: ZoneSource::OldOffset };
        }
    }
    machine_zone()
}

pub fn operator_zone_of_home(home: &std::path::Path) -> OperatorZone {
    operator_zone(crate::config::load_for_the_daemon(home).ok().as_ref())
}

pub fn operator_called(config: &crate::config::Config) -> Option<String> {
    plain_text(config, NAME_KEY).map(str::to_string)
}

pub fn agent_name(config: &crate::config::Config) -> Option<String> {
    plain_text(config, AGENT_NAME_KEY).map(str::to_string)
}

#[cfg(test)]
mod refusal_tests {
    #[test]
    fn saved_allow_password_rules_match_command_resolution() {
        use crate::sandbox::catastrophic::{catastrophic_posture_needs_password, hard_blocked_names, HIDDEN_DESTRUCTIVE_INTERPRETER_CODE, UNREAD_DESTRUCTIVE, UNREADABLE_AUTHORITY};
        let mut patterns = hard_blocked_names();
        patterns.extend([UNREAD_DESTRUCTIVE, UNREADABLE_AUTHORITY, HIDDEN_DESTRUCTIVE_INTERPRETER_CODE, "Shutdown/reboot"]);
        for pattern in patterns {
            assert_eq!(super::a_saved_allow_still_asks_for_the_password(pattern), catastrophic_posture_needs_password(pattern), "password policy differs for {pattern}");
        }
        assert!(!super::a_saved_allow_still_asks_for_the_password("Shutdown/reboot"));
        assert!(super::a_saved_allow_still_asks_for_the_password("Force-format"));
    }

    #[test]
    fn an_oversized_project_settings_file_is_refused_not_read_whole() {
        let root = crate::storage::scratch::root().join(format!("project-settings-oversized-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".resolute")).unwrap();
        std::fs::write(root.join(".resolute/config.toml"), format!("# {}\n", "x".repeat(crate::config::load::CONFIG_FILE_MOST as usize + 1))).unwrap();
        let read = super::project_values(&root);
        let _ = std::fs::remove_dir_all(&root);
        assert!(read.as_ref().is_err_and(|refusal| format!("{refusal:?}").contains("larger than")), "an oversized project settings file was read whole: {:?}", read.map(|_| ()));
    }

    #[test]
    fn a_replaced_settings_folder_does_not_redirect_a_project_write() { project_write_stays_inside_its_held_folder(false); }

    #[test]
    fn a_replaced_settings_file_does_not_redirect_a_project_write() { project_write_stays_inside_its_held_folder(true); }

    fn project_write_stays_inside_its_held_folder(member: bool) {
        {
            let base = crate::storage::scratch::root().join(format!("settings-held-{}-{:?}-{member}", std::process::id(), std::thread::current().id()));
            let _ = std::fs::remove_dir_all(&base);
            let project = base.join("project");
            let outside = base.join("outside");
            std::fs::create_dir_all(project.join(".resolute")).unwrap();
            std::fs::create_dir_all(&outside).unwrap();
            let original = "[display]\nline_numbers = false\n";
            std::fs::write(outside.join("config.toml"), original).unwrap();
            std::fs::write(project.join(".resolute/config.toml"), original).unwrap();
            let moved_project = project.clone();
            let moved_outside = outside.clone();
            super::BEFORE_PROJECT_WRITE.with(|held| *held.borrow_mut() = Some(Box::new(move || {
                if member {
                    std::fs::remove_file(moved_project.join(".resolute/config.toml")).unwrap();
                    std::os::unix::fs::symlink(moved_outside.join("config.toml"), moved_project.join(".resolute/config.toml")).unwrap();
                } else {
                    std::fs::rename(moved_project.join(".resolute"), moved_project.join("original")).unwrap();
                    std::os::unix::fs::symlink(&moved_outside, moved_project.join(".resolute")).unwrap();
                }
            })));
            let layout = crate::storage::Layout::at(base.join("home"));
            let result = super::write_to_the_project(&layout, &project, "display.line_numbers", "true");
            assert_eq!(std::fs::read_to_string(outside.join("config.toml")).unwrap(), original, "project settings changed an outside configuration");
            if member { assert!(result.is_err(), "a linked config was accepted"); }
            std::fs::remove_file(if member { project.join(".resolute/config.toml") } else {project.join(".resolute")}).unwrap();
            let control = super::write_to_the_project(&layout, &project, "display.line_numbers", "true").unwrap();
            assert_eq!(control["written_to"], serde_json::json!(project.join(".resolute/config.toml").display().to_string()));
            assert!(std::fs::read_to_string(project.join(".resolute/config.toml")).unwrap().contains("true"));
            super::write_to_the_project(&layout, &project, "display.line_numbers", "").unwrap();
            assert!(!std::fs::read_to_string(project.join(".resolute/config.toml")).unwrap().contains("line_numbers"));
            eprintln!("project folder/config replacement: outside configuration unchanged; ordinary set and unset: saved in project");
            let _ = std::fs::remove_dir_all(base);
        }
    }

    use super::*;

    #[test]
    fn a_row_says_whether_its_value_is_set_or_the_default() {
        let key = "context_management.tool_output_trim_chars".to_string();
        let unset = values(Some(&crate::config::from_str_for_test("")), std::slice::from_ref(&key));
        assert_eq!(unset[0]["set"], json!(false), "a value nobody wrote reads as set: {unset}");
        let written = values(
            Some(&crate::config::from_str_for_test("[context_management]\ntool_output_trim_chars = 5000\n")),
            std::slice::from_ref(&key),
        );
        assert_eq!(written[0]["value"], json!(5000), "the control failed: the written value did not load: {written}");
        assert_eq!(written[0]["set"], json!(true), "a value written in a layer reads as the default: {written}");
    }

    #[test]
    fn a_save_says_whether_it_waits_for_a_daemon_restart() {
        let root = crate::storage::scratch::root().join(format!(
            "settings-restart-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);
        let config = root.join("config.toml");
        let waits = write_where_it_belongs(&layout, &config, "dashboard.port", "18993").expect("the port was saved");
        let at_once = write_where_it_belongs(&layout, &config, "context_management.pin_threshold", "3")
            .expect("the threshold was saved");
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            at_once["daemon_restart"],
            json!(false),
            "the control failed: a setting each session reads was said to wait for a restart: {at_once}"
        );
        assert_eq!(
            waits["daemon_restart"],
            json!(true),
            "a dashboard setting the running daemon reads only at start was saved with no word that it waits: {waits}"
        );
    }

    #[test]
    fn a_platform_token_saved_says_it_waits_for_a_daemon_restart() {
        let root = crate::storage::scratch::root().join(format!(
            "settings-token-restart-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let saved = write_secret(&root.join("config.toml"), &root.join("secrets.toml"), "platforms.telegram.token", "123:abc");
        let _ = std::fs::remove_dir_all(&root);
        let saved = saved.unwrap_or_else(|refusal| panic!("{}", refusal.message()));
        assert_eq!(
            saved["daemon_restart"],
            json!(true),
            "a bot token the daemon reads only when it starts was saved with no word that it waits: {saved}"
        );
    }

    #[test]
    fn a_project_is_offered_only_settings_it_can_save_and_that_are_applied() {
        let offered = keys_a_project_may_set();
        assert!(
            offered.iter().any(|key| key == "display.line_numbers"),
            "the control failed: a display setting the project's configuration is read for is not offered: {offered:?}"
        );
        for key in &offered {
            let ty = crate::config::schema::declared_type(key).unwrap_or_else(|| panic!("`{key}` is offered and not declared"));
            assert!(a_scalar(ty), "`{key}` is offered as a one-line box, and every value typed in it is refused");
        }
        for key in ["display.theme", "display.color", "display.chat_font", "display.chat_size", "display.follow_the_latest"] {
            assert!(!offered.iter().any(|held| held == key), "`{key}` is offered to a project, and the page never reads a project's value of it");
        }
    }

    #[test]
    fn a_backup_setting_is_refused_by_every_door_but_the_one_that_asks_for_the_password() {
        let root = crate::storage::scratch::root().join(format!(
            "settings-backup-door-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);
        let control = write_where_it_belongs(&layout, &layout.config(), "context_management.pin_threshold", "3");
        let refused: Vec<(&str, bool)> = [("backup.keep", "1"), ("backup.enabled", "false"), ("backup.folder", "/tmp/elsewhere"), ("backup.days", "mon"), ("backup.time", "03:00"), ("backup.max_size", "1")]
            .iter()
            .map(|(key, raw)| (*key, write_where_it_belongs(&layout, &layout.config(), key, raw).is_err()))
            .collect();
        let written = std::fs::read_to_string(layout.config()).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&root);
        assert!(control.is_ok(), "the control failed: an ordinary setting was refused");
        for (key, was_refused) in refused {
            assert!(was_refused, "`{key}` was written without the user password the Backups page asks for:\n{written}");
        }
    }

    #[test]
    fn a_control_loosened_from_the_page_is_in_the_trust_log() {
        let root = crate::storage::scratch::root().join(format!(
            "settings-trust-log-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);
        let saved = set_from_the_page(&layout, "sandbox", "false", "from the page");
        let logged = std::fs::read_to_string(layout.daemon_log()).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&root);
        saved.unwrap_or_else(|refusal| panic!("{}", refusal.message()));
        assert!(
            logged.contains("`sandbox` was set to `false` from the page"),
            "the sandbox was turned off from the page and the trust log says nothing:\n{logged}"
        );
    }

    fn a_home_holding_a_secret(tag: &str) -> (std::path::PathBuf, crate::storage::Layout) {
        let root = crate::storage::scratch::root().join(format!(
            "settings-trust-redacted-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("config.toml"), "[model]\napi_key = \"held0back0kq7Zp2Vx9Lm4Rt8\"\n").unwrap();
        let layout = crate::storage::Layout::at(&root);
        (root, layout)
    }

    #[test]
    fn a_value_set_from_the_page_reaches_the_trust_log_with_a_held_secret_taken_out() {
        let (root, layout) = a_home_holding_a_secret("value");
        let saved = set_from_the_page(&layout, "mcp_server.unix_socket", "/run/held0back0kq7Zp2Vx9Lm4Rt8.sock", "from the page");
        let logged = std::fs::read_to_string(layout.daemon_log()).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&root);
        saved.unwrap_or_else(|refusal| panic!("{}", refusal.message()));
        assert!(logged.contains("`mcp_server.unix_socket` was set to `/run/"), "the control failed: the change is not in the trust log:\n{logged}");
        assert!(!logged.contains("held0back0kq7Zp2Vx9Lm4Rt8"), "a secret this machine holds was written to the daemon log in the value a page set:\n{logged}");
    }

    #[test]
    fn an_allow_that_would_still_ask_for_the_password_is_refused_with_the_two_real_choices() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("Rebel override write fixtures", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let root = crate::storage::scratch::root().join(format!(
            "settings-irreversible-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);
        let control = write_where_it_belongs(&layout, &layout.config(), "rebel.overrides.force_format", "confirm");
        let recoverable = write_where_it_belongs(&layout, &layout.config(), &crate::sandbox::catastrophic::posture_key("Shutdown/reboot"), "allow");
        let kept: Vec<&str> = crate::sandbox::catastrophic::hard_blocked_names().into_iter().filter(|pattern| a_saved_allow_still_asks_for_the_password(pattern)).collect();
        let said: Vec<(&str, Result<serde_json::Value, String>)> = kept
            .iter()
            .map(|pattern| (*pattern, write_where_it_belongs(&layout, &layout.config(), &crate::sandbox::catastrophic::posture_key(pattern), "allow").map_err(|why| why.to_string())))
            .collect();
        let _ = std::fs::remove_dir_all(&root);
        assert!(control.is_ok() && recoverable.is_ok(), "the control failed: a posture short of allow, or allow for a pattern Rebel still lets through, was refused");
        assert!(["Mass system chmod", "Force-format", "DD to disk", "Recursive delete home"].iter().all(|pattern| kept.contains(pattern)), "the patterns whose saved allow still asks for the password are not the ones the classifier keeps behind it: {kept:?}");
        for (pattern, written) in said {
            let why = written.err().unwrap_or_default();
            assert!(why.contains("No setting lets Rebel Mode run") && why.contains("`confirm`") && why.contains("`blocked`"), "`{pattern} = allow` was not refused saying no setting skips the password and naming the two real choices: {why}");
        }
    }

    fn refused(key: &str, raw: &str) -> String {
        let path = crate::storage::scratch::root().join(format!(
            "settings-refusal-{}-{:?}.toml",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_file(&path);
        let said = match write(&path, key, raw) {
            Ok(_) => panic!("`{key} = {raw}` was accepted"),
            Err(refusal) => refusal.message().to_string(),
        };
        let _ = std::fs::remove_file(&path);
        said
    }

    #[test]
    fn every_refusal_the_writer_composes_reads_as_one_sentence() {
        for (key, raw) in [
            ("allowed_tools", "alpha,beta"),
            ("platforms.allowed_chat_ids", "12345"),
            ("sandbox", "maybe"),
            ("model_timeout_sec", "words"),
            ("model.temperature", "warm"),
        ] {
            let said = refused(key, raw);
            assert!(
                !said.contains(".."),
                "the refusal for `{key}` carries a doubled stop: {said}"
            );
            assert!(
                said.ends_with('.'),
                "`{key}` is refused with a sentence that does not close: {said}"
            );
            assert!(
                said.starts_with(&format!("`{key}`")),
                "a refusal does not name the key it is about: {said}"
            );
        }
    }

    #[test]
    fn control_a_value_the_loader_takes_is_written() {
        let path = crate::storage::scratch::root().join(format!(
            "settings-accepted-{}-{:?}.toml",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_file(&path);
        write(&path, "sandbox", "false").expect("a declared boolean must be written");
        let held = std::fs::read_to_string(&path).expect("the file was written");
        assert!(held.contains("sandbox = false"), "{held}");
        let _ = std::fs::remove_file(&path);
    }
}

#[cfg(test)]
mod checked_read_tests {
    use super::*;
    #[test]
    fn project_settings_do_not_read_a_replaced_parent() {
        let temp = crate::storage::scratch::root().join(format!("checked-project-settings-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&temp).unwrap();
        let root = temp.join("project");
        let dir = root.join(".resolute");
        let outside = temp.join("outside");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(dir.join("config.toml"), "max_turns = 2\n").unwrap();
        std::fs::write(outside.join("config.toml"), "max_turns = 9\n").unwrap();
        let result = project_values_checked(&root, || {
            std::fs::rename(&dir, root.join("chosen")).unwrap();
            std::os::unix::fs::symlink(&outside, &dir).unwrap();
        });
        std::fs::remove_dir_all(&temp).unwrap();
        if let Ok(values) = result {
            let value = values.as_array().unwrap().iter().find(|entry| entry["key"] == "max_turns").unwrap();
            assert_ne!(value["value"], json!(9), "read settings through the replaced parent");
        }
    }
}

#[cfg(test)]
mod restart_tests {
    #[test]
    fn a_setting_the_daemon_takes_only_when_it_starts_says_a_restart_applies_it() {
        for key in ["file_permissions", "daemon_log.max_size_mb", "daemon_log.retain_days", "agent_runtime.answers_messages", "agent_runtime.multi_agent", crate::agents::connector::GROUP_CHATS_READ_MEMORY] {
            assert!(super::read_when_the_daemon_starts(key), "`{key}` is read once when the daemon starts, and changing it says nothing about a restart");
        }
        for key in [crate::daemon::platforms::CHAT_DAILY_COST_LIMIT, crate::daemon::platforms::CHAT_MONTHLY_COST_LIMIT, crate::agents::connector::OWNER_CHAT_APPROVALS] {
            assert!(!super::read_when_the_daemon_starts(key), "`{key}` is read for every chat message, and saving it restarts the daemon for nothing");
        }
        assert!(!super::read_when_the_daemon_starts("model.id"), "the control failed: a setting every session reads fresh asks for a restart");
        assert!(super::read_when_the_daemon_starts("daemon.shutdown_grace_secs"), "the control failed: a daemon setting no longer asks for a restart");
    }

    #[test]
    fn the_disk_floor_the_clock_reads_every_tick_does_not_ask_for_a_restart() {
        assert!(!super::read_when_the_daemon_starts("daemon.disk_free_floor_mb"), "the disk floor is read at every scheduler tick, and its change asks for a restart it does not need");
    }
}

#[cfg(test)]
mod dropped_at_load_tests {
    use super::*;

    fn fresh(name: &str) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
        let root = crate::storage::scratch::root().join(format!("{name}-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        let (home, project) = (root.join("home"), root.join("project"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        (root, home, project)
    }

    fn loaded(root: &Path, home: &Path, project: &Path) -> crate::config::Config {
        let paths = crate::config::load::Paths { system_dir: root.join("no-system"), user_dir: home.to_path_buf(), project_dir: project.join(".resolute") };
        crate::config::load(&paths).unwrap_or_else(|why| panic!("the configuration did not load: {why}"))
    }

    fn integer(config: &crate::config::Config, key: &str) -> Option<i64> {
        config.get(key).and_then(|entry| entry.node.as_integer())
    }

    #[test]
    fn a_ceiling_the_loader_strips_from_a_project_is_neither_offered_nor_saved() {
        let (root, home, project) = fresh("project-ceiling");
        let layout = crate::storage::Layout::at(&home);
        let offered = keys_a_project_may_set();
        let saved: Vec<(&str, Result<Value, Refusal>)> = [("memory.index_char_limit", "10"), ("memory.topic_char_limit", "10"), ("limits.container_memory_mb", "64"), ("limits.container_cpus", "1"), ("limits.container_pids_limit", "16")]
            .into_iter()
            .map(|(key, raw)| (key, write_to_the_project(&layout, &project, key, raw)))
            .collect();
        let file = std::fs::read_to_string(project.join(".resolute/config.toml")).unwrap_or_default();
        let control = write_to_the_project(&layout, &project, "display.line_numbers", "true");
        let applied = loaded(&root, &home, &project).get("display.line_numbers").and_then(|entry| entry.node.as_bool());
        let _ = std::fs::remove_dir_all(&root);
        assert!(control.is_ok() && applied == Some(true), "the control failed: a project setting the loader keeps was not saved and applied: {:?}, {applied:?}", control.map_err(|refusal| refusal.message().to_string()));
        for (key, answer) in saved {
            assert!(!offered.iter().any(|held| held == key), "`{key}` is offered to a project, and the loader drops a project's value of it");
            match answer {
                Ok(written) => panic!("`{key}` was saved and reported written, and the loader drops it from every project: {written}\n{file}"),
                Err(refusal) => assert!(refusal.message().contains("Manual: Configuration"), "the refusal of `{key}` names no manual section: {}", refusal.message()),
            }
        }
    }

    #[test]
    fn a_project_value_looser_than_the_owners_is_refused_and_a_tighter_one_is_saved() {
        let (root, home, project) = fresh("project-looser");
        std::fs::write(home.join("config.toml"), "max_turns = 5\n").unwrap();
        let layout = crate::storage::Layout::at(&home);
        let turns = write_to_the_project(&layout, &project, "max_turns", "50");
        let unlimited = write_to_the_project(&layout, &project, "unlimited_per_turn", "true");
        let file = std::fs::read_to_string(project.join(".resolute/config.toml")).unwrap_or_default();
        let tighter = write_to_the_project(&layout, &project, "max_turns", "3");
        let applied = integer(&loaded(&root, &home, &project), "max_turns");
        let _ = std::fs::remove_dir_all(&root);
        assert!(tighter.is_ok() && applied == Some(3), "the control failed: a tighter project max_turns was not saved and applied: {:?}, {applied:?}", tighter.map_err(|refusal| refusal.message().to_string()));
        for (key, answer) in [("max_turns", turns), ("unlimited_per_turn", unlimited)] {
            match answer {
                Ok(written) => panic!("a looser project `{key}` was saved and reported written, and the loader drops it at every load: {written}\n{file}"),
                Err(refusal) => assert!(refusal.message().contains("looser") && refusal.message().contains("Manual: Configuration"), "the refusal of `{key}` does not say why or where to read: {}", refusal.message()),
            }
        }
    }

    #[test]
    fn a_key_read_from_the_system_layer_only_is_not_saved_into_the_user_configuration() {
        let (root, home, _) = fresh("page-system-only");
        let layout = crate::storage::Layout::at(&home);
        let saved: Vec<(&str, Result<Value, Refusal>)> = [("file_permissions", "0640"), ("data_root", "/var/lib/elsewhere")]
            .into_iter()
            .flat_map(|(key, raw)| [(key, set_from_the_page(&layout, key, raw, "from the page")), (key, write_where_it_belongs(&layout, &layout.config(), key, raw))])
            .collect();
        let file = std::fs::read_to_string(layout.config()).unwrap_or_default();
        let control = set_from_the_page(&layout, "context_management.pin_threshold", "3", "from the page");
        let _ = std::fs::remove_dir_all(&root);
        assert!(control.is_ok(), "the control failed: an ordinary setting was refused from the page: {:?}", control.map_err(|refusal| refusal.message().to_string()));
        for (key, answer) in saved {
            match answer {
                Ok(written) => panic!("`{key}` was saved into the user configuration, and the loader reads it from the system layer only: {written}\n{file}"),
                Err(refusal) => assert!(refusal.message().contains("/etc/resolute/config.toml") && refusal.message().contains("Manual: Configuration"), "the refusal of `{key}` does not say where it is read: {}", refusal.message()),
            }
        }
    }
}

#[cfg(test)]
mod model_edit_refusal_tests {
    #[test]
    fn an_incomplete_model_edit_names_the_operator_and_belongs_to_the_caller() {
        let dir = crate::storage::scratch::root().join(format!("model-refusal-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        crate::config::edit::with_model_system(&dir.join("missing-system.toml"), || {
            let path = dir.join("config.toml");
            for key in ["model.backend", "model.base_url"] {
                let refusal = super::write(&path, key, if key == "model.backend" { "ollama" } else { "http://localhost/v1" }).unwrap_err();
                assert!(refusal.is_the_callers_fault(), "{}", refusal.told());
                assert!(refusal.told().contains("operator") && refusal.told().contains("model.id"));
            }
            crate::config::edit::set_many(&path, vec![("model.backend", crate::config::edit::Setting::Str("ollama".into())), ("model.id", crate::config::edit::Setting::Str("served".into()))]).unwrap();
            let refusal = super::write(&path, "model.id", "").unwrap_err();
            assert!(refusal.is_the_callers_fault());
            assert!(refusal.told().contains("operator") && refusal.told().contains("model.id"));
            assert!(super::write(&path, "model.base_url", "http://localhost/v1").is_ok());
            std::fs::remove_dir_all(dir).unwrap();
        });
    }
}

#[cfg(test)]
mod refusal_repair_gate {
    use super::*;

    #[test]
    fn does_project_settings_repair_follow_the_actual_io_cause() {
        let path = Path::new("project/.resolute");
        let access = project_io_refusal(path, &std::io::Error::from_raw_os_error(libc::EACCES), false).told();
        assert!(access.contains("operator") && access.contains("access") && !access.contains("Move the link"), "{access}");
        let space = project_io_refusal(path, &std::io::Error::from_raw_os_error(libc::ENOSPC), false).told();
        assert!(space.contains("space") && !space.contains("Give this account"), "{space}");
        let internal = project_io_refusal(path, &std::io::Error::from_raw_os_error(libc::EMFILE), false).told();
        assert!(internal.contains("maintainer") && !internal.contains("Move the link"), "{internal}");
        let link = project_io_refusal(path, &std::io::Error::from_raw_os_error(libc::ELOOP), true).told();
        assert!(link.contains("operator") && link.contains("link"), "{link}");
        let dir = crate::storage::scratch::root().join(format!("project-repair-{}-{:?}", std::process::id(), std::thread::current().id()));
        let project = dir.join("project");
        let layout = crate::storage::Layout::at(dir.join("home"));
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join(".resolute"), "ordinary file").unwrap();
        let owner_only = write_to_the_project(&layout, &project, "display.follow_the_latest", "false").unwrap_err().told();
        assert!(owner_only.contains("not a project's to set") && owner_only.contains("own configuration"), "{owner_only}");
        let failed = write_to_the_project(&layout, &project, "display.line_numbers", "false").unwrap_err().told();
        std::fs::remove_file(project.join(".resolute")).unwrap();
        let still_owner_only = write_to_the_project(&layout, &project, "display.follow_the_latest", "false").unwrap_err().told();
        let control = write_to_the_project(&layout, &project, "display.line_numbers", "false");
        std::fs::remove_dir_all(&dir).unwrap();
        for refused in [&owner_only, &still_owner_only] {
            assert!(refused.contains("not a project's to set") && refused.contains("own configuration"), "{refused}");
        }
        assert!(control.is_ok(), "{control:?}");
        assert!(failed.contains("operator") && !failed.contains("Move the link"), "{failed}");

    }

}

#[cfg(test)]
mod list_save_tests {
    #[test]
    fn platform_lists_keep_strings_empty_arrays_and_refuse_other_keys() {
        let root = crate::storage::scratch::root().join(format!("platform-list-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);
        for key in ["platforms.allowed_chat_ids", "platforms.allowed_user_ids"] {
            let values = vec!["-42".into(), "room-with-spaces and \"quotes\"".into()];
            let saved = super::set_list_from_the_page(&layout, key, &values, "from the page").unwrap();
            assert_eq!(saved["daemon_restart"], true);
            assert_eq!(saved["cleared"], false);
            let text = std::fs::read_to_string(layout.config()).unwrap();
            let doc = text.parse::<toml_edit::DocumentMut>().unwrap();
            let leaf = key.rsplit('.').next().unwrap();
            let held = doc["platforms"][leaf].as_array().unwrap();
            assert_eq!(held.iter().map(|value| value.as_str().unwrap()).collect::<Vec<_>>(), values.iter().map(String::as_str).collect::<Vec<_>>());
            super::set_list_from_the_page(&layout, key, &[], "from the page").unwrap();
            let doc = std::fs::read_to_string(layout.config()).unwrap().parse::<toml_edit::DocumentMut>().unwrap();
            assert!(doc["platforms"][leaf].as_array().unwrap().is_empty());
        }
        let before = std::fs::read(layout.config()).unwrap();
        for key in ["operator.name", "platforms.unknown", "backup.days"] {
            let refused = super::set_list_from_the_page(&layout, key, &["bad".into()], "from the page").unwrap_err().told();
            assert!(refused.contains(key), "{refused}");
            assert_eq!(std::fs::read(layout.config()).unwrap(), before);
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn platform_lists_refuse_unsafe_values_without_changing_config() {
        let root = crate::storage::scratch::root().join(format!("list-validation-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);
        let key = "platforms.allowed_chat_ids";
        super::set_list_from_the_page(&layout, key, &["room".into()], "from the page").unwrap();
        let before = std::fs::read(layout.config()).unwrap();
        for bad in ["${X}", "${", "secrets:x", "a\nb", "a\tb", "\0"] {
            let refused = super::set_list_from_the_page(&layout, key, &["room".into(), bad.into()], "from the page").unwrap_err().told();
            assert!(refused.contains(&format!("{bad:?}")), "{refused}");
            assert_eq!(std::fs::read(layout.config()).unwrap(), before);
        }
        for bad in ["", "   "] {
            let refused = super::set_list_from_the_page(&layout, key, &["room".into(), bad.into()], "from the page").unwrap_err().told();
            assert!(refused.contains("row 2 is empty"), "{refused}");
            assert_eq!(std::fs::read(layout.config()).unwrap(), before);
        }
        let long = "x".repeat(4097);
        assert!(super::set_list_from_the_page(&layout, key, &[long], "from the page").is_err());
        assert!(super::set_list_from_the_page(&layout, key, &vec!["room".into(); 1025], "from the page").is_err());
        assert_eq!(std::fs::read(layout.config()).unwrap(), before);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn platform_lists_trim_values_and_log_them_with_secrets_redacted() {
        let root = crate::storage::scratch::root().join(format!("list-trust-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("config.toml"), "[model]\napi_key = \"held0back0kq7Zp2Vx9Lm4Rt8\"\n").unwrap();
        let layout = crate::storage::Layout::at(&root);
        let key = "platforms.allowed_user_ids";
        let saved = super::set_list_from_the_page(&layout, key, &[" -42 ".into(), "room-held0back0kq7Zp2Vx9Lm4Rt8".into()], "from the page").unwrap();
        assert_eq!(saved["values"][0], "-42");
        let doc = std::fs::read_to_string(layout.config()).unwrap().parse::<toml_edit::DocumentMut>().unwrap();
        assert_eq!(doc["platforms"]["allowed_user_ids"][0].as_str(), Some("-42"));
        let log = std::fs::read_to_string(crate::security::trust_log::kept_at(&layout)).unwrap();
        assert!(log.contains("-42") && log.contains("room-"), "{log}");
        assert!(!log.contains("held0back0kq7Zp2Vx9Lm4Rt8"), "{log}");
        super::set_list_from_the_page(&layout, key, &vec!["room".into(); 1024], "from the page").unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

}

#[cfg(test)]
mod retired_tool_limit_tests {
    #[test]
    fn setting_the_retired_tool_limit_is_refused_in_plain_words_and_nothing_is_written() {
        let home = crate::storage::scratch::root().join(format!("retired-tool-limit-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let layout = crate::storage::Layout::at(&home);
        let mut wrong = Vec::new();
        for raw in ["64", "128", "256", "512", ""] {
            match super::set_from_the_page(&layout, "mcp.tools_per_server", raw, "from the page") {
                Ok(answer) => wrong.push(format!("setting.set took `{raw}`: {answer}")),
                Err(refused) if !(refused.told().contains("no longer a setting") && refused.told().contains("every tool is available") && refused.told().contains("Nothing was saved") && refused.told().contains("resolute config unset mcp.tools_per_server")) => wrong.push(format!("`{raw}` was refused without the plain words: {}", refused.told())),
                Err(_) => {}
            }
        }
        let written = std::fs::read_to_string(layout.config()).unwrap_or_default();
        let control = super::set_from_the_page(&layout, "mcp.subscriptions_global", "150", "from the page");
        std::fs::remove_dir_all(&home).unwrap();
        assert!(control.is_ok(), "the control: a neighboring MCP setting could not be saved either, so the refusal above says nothing: {control:?}");
        assert!(!written.contains("tools_per_server"), "a refused retired setting was still written: {written}");
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn a_configuration_still_setting_the_tool_limit_loads_with_one_plain_note() {
        let home = crate::storage::scratch::root().join(format!("stale-tool-limit-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let mut wrong = Vec::new();
        for stale in ["64", "128", "100", "0", "-128", "\"many\""] {
            std::fs::write(home.join("config.toml"), format!("[mcp]\ntools_per_server = {stale}\nsubscriptions_global = 150\n")).unwrap();
            match crate::config::load_for_the_daemon(&home) {
                Ok(config) => {
                    let notes: Vec<String> = config.warnings().map(|note| note.message.clone()).filter(|note| note.contains("tools_per_server")).collect();
                    if notes.len() != 1 || !notes[0].contains("no longer read") || !notes[0].contains("every tool is available") || !notes[0].contains("resolute config unset mcp.tools_per_server") {
                        wrong.push(format!("`{stale}` loaded without one plain note: {notes:?}"));
                    }
                    if config.get("mcp.subscriptions_global").and_then(|entry| entry.node.as_integer()) != Some(150) {
                        wrong.push(format!("`{stale}` loaded but the rest of [mcp] was lost"));
                    }
                }
                Err(why) => wrong.push(format!("a configuration setting `tools_per_server = {stale}` did not load: {why}")),
            }
        }
        std::fs::remove_dir_all(&home).unwrap();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn the_configuration_defaults_no_longer_list_a_tool_limit() {
        let listing = crate::config::schema::declared_listing();
        assert!(listing.lines().any(|line| line.starts_with("mcp.subscriptions_global")), "the control: the defaults listing has no [mcp] rows at all: {listing}");
        assert!(!listing.contains("tools_per_server"), "the defaults still list the retired tool limit: {listing}");
    }
}
