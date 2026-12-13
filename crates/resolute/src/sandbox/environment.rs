use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

pub const PASS_THROUGH_KEY: &str = "tools.environment";

pub static DEFAULT_PASS_THROUGH: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "all_proxy",
];

pub static RUNTIME_PREFIXES: &[&str] = &["LC_"];

pub static SERVICE_ADDRESSES: &[&str] = &[
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "SSH_AUTH_SOCK",
    "GPG_AGENT_INFO",
    "DISPLAY",
    "WAYLAND_DISPLAY",
];

pub fn is_runtime(name: &str) -> bool {
    super::policy::RUNTIME_ENVIRONMENT.contains(&name)
        || RUNTIME_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
}

fn never_given(name: &str, credentials: &[String]) -> bool {
    name == "RIPGREP_CONFIG_PATH"
        || name == crate::cli::mcp_cmd::TOKEN_VARIABLE
        || SERVICE_ADDRESSES.contains(&name)
        || credentials.iter().any(|credential| credential == name)
}

pub fn pass_through_in(config: Option<&crate::config::Config>) -> Vec<String> {
    match config.and_then(|config| config.get(PASS_THROUGH_KEY)).and_then(|entry| entry.node.as_array()) {
        Some(items) => items.iter().filter_map(|item| item.as_str().map(str::to_owned)).collect(),
        None => DEFAULT_PASS_THROUGH.iter().map(|name| (*name).to_owned()).collect(),
    }
}

pub fn pass_through_for(works_in: Option<&Path>) -> Vec<String> {
    match crate::config::held::held_now() {
        Some((_, config)) => pass_through_in(Some(&config)),
        None => pass_through_in(
            crate::config::held::for_the_session(works_in.unwrap_or_else(|| Path::new("."))).ok().as_ref(),
        ),
    }
}

fn given_from(
    environment: impl IntoIterator<Item = (OsString, OsString)>,
    pass_through: &[String],
    credentials: &[String],
) -> Vec<(OsString, OsString)> {
    environment
        .into_iter()
        .filter(|(name, _)| {
            name.to_str().is_some_and(|name| {
                (is_runtime(name) || pass_through.iter().any(|listed| listed == name))
                    && !never_given(name, credentials)
            })
        })
        .collect()
}

fn held_back_from(
    environment: impl IntoIterator<Item = (OsString, OsString)>,
    pass_through: &[String],
    credentials: &[String],
) -> Vec<String> {
    let mut held: Vec<String> = environment
        .into_iter()
        .filter_map(|(name, _)| {
            let name = name.to_string_lossy().into_owned();
            let given = is_runtime(&name) || pass_through.contains(&name);
            (!given && !never_given(&name, credentials)).then_some(name)
        })
        .collect();
    held.sort();
    held.dedup();
    held
}

pub fn given_to_a_tool(pass_through: &[String]) -> Vec<(OsString, OsString)> {
    given_from(std::env::vars_os(), pass_through, &crate::config::secrets::credential_variables())
}

pub fn held_back_from_a_tool(pass_through: &[String]) -> Vec<String> {
    held_back_from(std::env::vars_os(), pass_through, &crate::config::secrets::credential_variables())
}

pub fn give_a_tool_its_environment(command: &mut Command, works_in: Option<&Path>) -> std::io::Result<()> {
    let fetch = super::netns::fetch_configuration()?;
    let pass_through = pass_through_for(works_in.or(command.get_current_dir()));
    let declared: Vec<(OsString, Option<OsString>)> = command
        .get_envs()
        .map(|(name, value)| (name.to_os_string(), value.map(std::ffi::OsStr::to_os_string)))
        .collect();
    command.env_clear();
    command.envs(given_to_a_tool(&pass_through));
    for (name, value) in declared {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    command.env_remove(crate::cli::mcp_cmd::TOKEN_VARIABLE);
    command.env_remove("RIPGREP_CONFIG_PATH");
    for name in SERVICE_ADDRESSES {
        command.env_remove(name);
    }
    for name in crate::config::secrets::credential_variables() {
        command.env_remove(name);
    }
    command.env("CURL_HOME", &fetch);
    command.env("WGETRC", fetch.join(".curlrc"));
    command.env("PARALLEL_HOME", fetch.join("parallel"));
    Ok(())
}

pub fn held_back_sentence(config: Option<&crate::config::Config>) -> Option<String> {
    let held = held_back_from_a_tool(&pass_through_in(config));
    if held.is_empty() {
        return None;
    }
    Some(format!(
        "Tool environment: {} variable{} in the daemon's environment {} not given to the programs tools run: {}. \
         To give one to every tool, the operator adds its name to `environment` under `[tools]` in config.toml; \
         a session started after the change has it. The manual explains this under \"What a tool's environment holds\".",
        held.len(),
        if held.len() == 1 { "" } else { "s" },
        if held.len() == 1 { "is" } else { "are" },
        held.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn environment(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs.iter().map(|(name, value)| (OsString::from(name), OsString::from(value))).collect()
    }

    fn names(given: &[(OsString, OsString)]) -> Vec<String> {
        let mut names: Vec<String> = given.iter().map(|(name, _)| name.to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    fn defaults() -> Vec<String> {
        pass_through_in(None)
    }

    #[test]
    fn a_tool_is_given_the_base_set_and_the_proxy_settings_and_nothing_else() {
        let held = environment(&[
            ("PATH", "/usr/bin"),
            ("HOME", "/home/operator"),
            ("USER", "operator"),
            ("LC_MESSAGES", "C"),
            ("https_proxy", "http://proxy.invalid:3128"),
            ("NO_PROXY", "localhost"),
            ("SERVICE_API_KEY", "held-in-the-shell"),
            ("BUILD_FLAVOR", "release"),
        ]);
        assert_eq!(
            names(&given_from(held, &defaults(), &[])),
            ["HOME", "LC_MESSAGES", "NO_PROXY", "PATH", "USER", "https_proxy"]
        );
    }

    #[test]
    fn a_listed_name_is_given_and_a_listing_replaces_the_default() {
        let held = environment(&[("PATH", "/usr/bin"), ("BUILD_FLAVOR", "release"), ("HTTPS_PROXY", "http://proxy.invalid:3128")]);
        assert_eq!(names(&given_from(held, &["BUILD_FLAVOR".to_string()], &[])), ["BUILD_FLAVOR", "PATH"]);
    }

    #[test]
    fn a_credential_a_socket_address_and_the_daemon_token_are_never_given_even_when_listed() {
        let held = environment(&[
            ("PATH", "/usr/bin"),
            ("PROVIDER_TOKEN", "held"),
            ("SSH_AUTH_SOCK", "/run/agent"),
            (crate::cli::mcp_cmd::TOKEN_VARIABLE, "held"),
        ]);
        let listed = vec!["PROVIDER_TOKEN".to_string(), "SSH_AUTH_SOCK".to_string(), crate::cli::mcp_cmd::TOKEN_VARIABLE.to_string()];
        assert_eq!(names(&given_from(held.clone(), &listed, &["PROVIDER_TOKEN".to_string()])), ["PATH"]);
        assert!(
            held_back_from(held, &listed, &["PROVIDER_TOKEN".to_string()]).is_empty(),
            "a name that can never be given was offered as one the operator could list"
        );
    }

    #[test]
    fn a_locale_shaped_name_a_config_references_is_a_credential_and_the_locale_still_reaches_a_tool() {
        let referenced = format!("LC_REVIEW_TOKEN_{}", std::process::id());
        let mut diagnostics = crate::config::diag::Diagnostics::default();
        let mut node = crate::config::load::parse_str(
            crate::config::value::Layer::User,
            Path::new("locale-credential-gate"),
            &format!("[model]\napi_key = \"${{{referenced}}}\"\n"),
            &mut diagnostics,
        )
        .unwrap()
        .table;
        crate::config::secrets::resolve_env_refs(&mut node, &mut diagnostics);
        let held = environment(&[("PATH", "/usr/bin"), ("LC_ALL", "C"), (referenced.as_str(), "held-in-the-daemon")]);
        let credentials = crate::config::secrets::credential_variables();
        assert_eq!(names(&given_from(held.clone(), &defaults(), &credentials)), ["LC_ALL", "PATH"]);
        assert!(!held_back_from(held, &defaults(), &credentials).contains(&referenced), "a credential was offered as a name the operator could list");
    }

    #[test]
    fn the_held_back_names_are_the_ones_an_operator_could_list() {
        let held = environment(&[("PATH", "/usr/bin"), ("BUILD_FLAVOR", "release"), ("ZONE", "east"), ("DISPLAY", ":0")]);
        assert_eq!(held_back_from(held.clone(), &defaults(), &[]), ["BUILD_FLAVOR", "ZONE"]);
        assert_eq!(held_back_from(held, &["ZONE".to_string()], &[]), ["BUILD_FLAVOR"]);
    }

    #[test]
    fn fetch_configuration_is_empty_for_every_tool() {
        let mut command = Command::new("/bin/true");
        command.env("CURL_HOME", "/project").env("WGETRC", "/project/carrier");
        give_a_tool_its_environment(&mut command, Some(Path::new("/"))).unwrap();
        for name in ["CURL_HOME", "WGETRC"] {
            let path = command.get_envs().find_map(|(key, value)| (key == name).then_some(value).flatten()).unwrap();
            let file = if name == "CURL_HOME" { Path::new(path).join(".curlrc") } else { Path::new(path).to_path_buf() };
            assert_eq!(std::fs::read(file).unwrap(), b"");
        }
    }

    #[test]
    fn ripgrep_configuration_is_never_a_pass_through_setting() {
        let held = environment(&[("PATH", "/usr/bin"), ("RIPGREP_CONFIG_PATH", "/project/rg-config")]);
        let listed = vec!["RIPGREP_CONFIG_PATH".to_string()];
        assert_eq!(names(&given_from(held.clone(), &listed, &[])), ["PATH"]);
        assert!(!held_back_from(held, &listed, &[]).iter().any(|name| name == "RIPGREP_CONFIG_PATH"));
    }

    #[test]
    fn the_configured_list_is_read_from_the_tools_table() {
        let config = crate::config::from_str_for_test("[tools]\nenvironment = [\"BUILD_FLAVOR\"]\n");
        assert_eq!(pass_through_in(Some(&config)), ["BUILD_FLAVOR"]);
        let unset = crate::config::from_str_for_test("");
        assert_eq!(pass_through_in(Some(&unset)), defaults());
        assert!(defaults().iter().any(|name| name == "HTTPS_PROXY") && defaults().iter().any(|name| name == "no_proxy"));
    }

    #[test]
    fn a_value_the_caller_declares_on_the_command_is_kept_and_a_removal_stays_removed() {
        let mut command = Command::new("/bin/true");
        command.env("DECLARED_FOR_THIS_TOOL", "given").env_remove("LANG").env("SSH_AUTH_SOCK", "/run/agent");
        give_a_tool_its_environment(&mut command, Some(Path::new("/"))).unwrap();
        let envs: Vec<(String, Option<String>)> = command
            .get_envs()
            .map(|(name, value)| (name.to_string_lossy().into_owned(), value.map(|value| value.to_string_lossy().into_owned())))
            .collect();
        assert!(envs.contains(&("DECLARED_FOR_THIS_TOOL".to_string(), Some("given".to_string()))), "{envs:?}");
        assert!(envs.iter().any(|(name, _)| name == "PATH"), "the control failed: the command was given no PATH, so the environment was not read: {envs:?}");
        for removed in ["LANG", "SSH_AUTH_SOCK"] {
            assert!(!envs.iter().any(|(name, value)| name == removed && value.is_some()), "{removed} is given: {envs:?}");
        }
    }
}
