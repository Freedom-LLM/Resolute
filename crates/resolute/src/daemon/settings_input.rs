use crate::config::schema::Ty;
use crate::refusal::Refusal;

pub fn scalar_setting_type(key: &str) -> Option<&'static Ty> {
    let mut parts = key.split('.');
    let first = parts.next()?;
    let mut ty = &crate::config::schema::ROOT.iter().find(|field| field.key == first)?.ty;
    for part in parts {
        ty = match ty {
            Ty::Table(fields) => &fields.iter().find(|field| field.key == part)?.ty,
            Ty::MapOf(inner) => inner,
            Ty::Free => return None,
            _ => return None,
        };
    }
    Some(ty)
}

fn a_provider_key(key: &str) -> bool {
    crate::cli::providers::find(key).is_some() || crate::cli::providers::a_name_for_your_own(key).as_deref() == Ok(key)
}

pub fn a_provider_nobody_added(home: &std::path::Path, key: &str) -> Option<Refusal> {
    let named = key.strip_prefix("providers.")?.split('.').next()?;
    if crate::cli::providers::find(named).is_some() {
        return None;
    }
    let config = crate::config::load_for_the_daemon(home).ok();
    match crate::cli::providers::own(config.as_ref()).iter().any(|held| held.key == named) {
        true => None,
        false => Some(Refusal::of_the_caller(format!(
            "`{key}` requires a supported provider and its base_url or api_key field; choose a provider in Settings. Edit this field and save again. Nothing was saved."
        ))),
    }
}

pub fn operator_value_refusal(key: &str, value: &str, credential: bool) -> Result<(), Refusal> {
    if super::mail_config::refused_until_there_is_an_email_agent(key) {
        return Err(Refusal::of_the_caller(super::mail_config::no_email_agent(key)));
    }
    let refuse = |why: &str| Refusal::of_the_caller(format!("`{key}` {why}. Edit this field and save again. Nothing was saved."));
    let limit = if credential { 16384 } else { 4096 };
    if value.len() > limit { return Err(refuse(&format!("exceeds the supported limit of {limit} bytes"))); }
    if value.chars().any(char::is_control) { return Err(refuse("must not contain control characters; enter a single-line value")); }
    if value.starts_with("${") || value.starts_with(crate::config::secrets::SECRETS_PREFIX) {
        let leaf = key.rsplit('.').next().unwrap_or(key);
        if credential || crate::config::is_a_secret(key, leaf) {
            return Err(Refusal::of_the_caller(format!(
                "`{key}` requires a literal value here, the credential itself. {} {} A reference written into config.toml by hand is checked by `resolute config check`. Nothing was saved.",
                super::settings::A_CREDENTIAL_IS_KEPT_IN_THE_SECRETS_FILE,
                super::settings::where_a_credential_goes(key)
            )));
        }
        return Err(refuse("requires a literal value here; configure reference syntax directly in config.toml and run resolute config check"));
    }
    if credential {
        if value != value.trim() { return Err(refuse("must not have leading or trailing whitespace; enter the credential exactly")); }
        return Ok(());
    }
    if value.trim().is_empty() { return Ok(()); }
    if key == "backup.time" {
        let plan = crate::backup::BackupPlan { enabled: false, time: value.into(), days: Vec::new(), keep: 1, folder: std::path::PathBuf::new(), max_size: None };
        crate::backup::validate_backup_plan(&plan).map_err(|why| refuse(&why))?;
    }
    if key == "backup.folder" && !crate::config::load::expand_home(value).is_absolute() {
        return Err(refuse("requires an absolute folder outside the data root"));
    }
    if key == "operator.email" {
        let valid = value.len() <= 254 && value.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty() && local.len() <= 64 && !local.starts_with('.') && !local.ends_with('.') && !local.contains("..")
                && local.bytes().all(|byte| byte.is_ascii_alphanumeric() || b".!#$%&'*+-/=?^_`{|}~".contains(&byte))
                && mail_host(domain)
        });
        if !valid { return Err(refuse("requires one email address such as user@example.com, at most 254 bytes")); }
    }
    if key.ends_with(".port") || key.ends_with("_port") {
        let zero = matches!(key, "dashboard.port");
        if value.parse::<u16>().ok().is_none_or(|port| port == 0 && !zero) {
            return Err(refuse(if zero { "requires a whole-number port from 0 to 65535" } else { "requires a whole-number port from 1 to 65535" }));
        }
    }
    if key.ends_with(".base_url") || key.ends_with(".webhook_url") {
        let parsed = reqwest::Url::parse(value);
        if value != value.trim() || value.chars().any(char::is_whitespace) || parsed.as_ref().ok().is_none_or(|url|
            !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() || !url.username().is_empty() || url.password().is_some() || url.fragment().is_some()) {
            return Err(refuse("requires an HTTP or HTTPS endpoint with a host and valid port, without whitespace, credentials or a fragment"));
        }
    }
    if key == "model.max_tokens" && value.parse::<u32>().ok().is_none_or(|count| count == 0) {
        return Err(refuse("requires a whole number from 1 to 4294967295; larger values cannot reach the model request"));
    }
    if key.starts_with("providers.") {
        let parts: Vec<_> = key.split('.').collect();
        if parts.len() != 3 || !a_provider_key(parts[1]) || !matches!(parts[2], "base_url" | "api_key") {
            return Err(refuse("requires a supported provider and its base_url or api_key field; choose a provider in Settings"));
        }
    }
    if key == "model.backend" && crate::cli::providers::find(value).is_none() {
        let offered = crate::cli::providers::PROVIDERS.iter().map(|provider| provider.key).collect::<Vec<_>>().join(", ");
        return Err(refuse(&format!("requires a supported provider: {offered}")));
    }
    if key == "display.chat_size" && !["Small", "Medium", "Large", "Extra large"].contains(&value) {
        return Err(refuse("requires Small, Medium, Large or Extra large"));
    }
    if key == "file_permissions" && crate::storage::perms::Policy::from_config(Some(value)).is_err() {
        return Err(refuse("requires an octal file mode without world access, such as 0600 or 0640"));
    }
    if key == super::settings::TIME_ZONE_KEY && super::settings::named_zone(value).is_none() {
        return Err(refuse("requires a named time zone such as America/Denver or Europe/London; choose one from the list"));
    }
    if matches!(key, "operator.name" | "operator.agent_name") && value.chars().count() > 256 { return Err(refuse("requires a name of at most 256 characters")); }
    if key == "dashboard.bind" && value.parse::<std::net::IpAddr>().is_err() && !crate::daemon::dashboard::bind_is_home(value) {
        return Err(refuse("requires an IP address without a port, or `home` for this machine's address on its home network; choose where the daemon should listen"));
    }
    if key == "platforms.telegram.webhook_bind" && value.parse::<std::net::IpAddr>().is_err() {
        return Err(refuse("requires an IP address without a port; choose the interface the daemon should listen on"));
    }
    if key.starts_with("stores.") || key == "data_root" {
        if value != value.trim() { return Err(refuse("requires a directory path without leading or trailing whitespace")); }
        let path = crate::config::load::expand_home(value);
        if !path.is_absolute() {
            return Err(refuse("requires a full path, or one that starts with ~/; a relative path would be read from wherever each process happens to start"));
        }
        let ancestor = path.ancestors().find(|path| path.exists()).unwrap_or_else(|| std::path::Path::new("."));
        if !ancestor.is_dir() || std::fs::read_dir(ancestor).is_err() || !directory_accepts_writes(ancestor) {
            return Err(refuse("requires a writable directory or a new directory under a writable parent; choose another path or fix its permissions"));
        }
    }
    Ok(())
}

fn mail_host(value: &str) -> bool {
    !value.is_empty() && value.len() <= 253 && value.split('.').all(|label| !label.is_empty() && label.len() <= 63 && !label.starts_with('-') && !label.ends_with('-') && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'))
}

fn directory_accepts_writes(path: &std::path::Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return false; };
    // SAFETY: path is a live, terminated C string and the flags only query access.
    unsafe { libc::faccessat(libc::AT_FDCWD, path.as_ptr(), libc::W_OK | libc::X_OK, libc::AT_EACCESS) == 0 }
}
