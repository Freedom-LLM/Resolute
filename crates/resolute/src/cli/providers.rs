use crate::gateway::AdapterId;

pub struct Provider {
    pub key: &'static str,
    pub label: &'static str,
    pub adapter: AdapterId,
    pub base_url: &'static str,
    pub needs_key: bool,
}

impl Provider {
    pub fn is_local(&self) -> bool {
        !self.needs_key
    }
}

pub static PROVIDERS: &[Provider] = &[
    Provider {
        key: "openrouter",
        label: "OpenRouter",
        adapter: AdapterId::OpenAiCompat,
        base_url: "https://openrouter.ai/api/v1",
        needs_key: true,
    },
    Provider {
        key: "anthropic",
        label: "Anthropic",
        adapter: AdapterId::AnthropicNative,
        base_url: "https://api.anthropic.com",
        needs_key: true,
    },
    Provider {
        key: "openai",
        label: "OpenAI",
        adapter: AdapterId::OpenAiCompat,
        base_url: "https://api.openai.com/v1",
        needs_key: true,
    },
    Provider {
        key: "xai",
        label: "xAI (Grok)",
        adapter: AdapterId::OpenAiCompat,
        base_url: "https://api.x.ai/v1",
        needs_key: true,
    },
    Provider {
        key: "google",
        label: "Google Gemini",
        adapter: AdapterId::GoogleGemini,
        base_url: "https://generativelanguage.googleapis.com/v1beta",
        needs_key: true,
    },
    Provider {
        key: "zai",
        label: "Z.ai (GLM)",
        adapter: AdapterId::OpenAiCompat,
        base_url: "https://api.z.ai/api/paas/v4",
        needs_key: true,
    },
    Provider {
        key: "moonshot",
        label: "Moonshot (Kimi)",
        adapter: AdapterId::OpenAiCompat,
        base_url: "https://api.moonshot.ai/v1",
        needs_key: true,
    },
    Provider {
        key: "deepseek",
        label: "DeepSeek",
        adapter: AdapterId::OpenAiCompat,
        base_url: "https://api.deepseek.com/v1",
        needs_key: true,
    },
    Provider {
        key: "ollama",
        label: "Ollama (local)",
        adapter: AdapterId::OpenAiCompat,
        base_url: "http://localhost:11434/v1",
        needs_key: false,
    },
    Provider {
        key: "llamacpp",
        label: "llama.cpp server (local)",
        adapter: AdapterId::LlamaCpp,
        base_url: "http://localhost:8080",
        needs_key: false,
    },
    Provider {
        key: "lmstudio",
        label: "LM Studio (local)",
        adapter: AdapterId::OpenAiCompat,
        base_url: "http://localhost:1234/v1",
        needs_key: false,
    },
    Provider {
        key: "vllm",
        label: "vLLM (local)",
        adapter: AdapterId::OpenAiCompat,
        base_url: "http://localhost:8000/v1",
        needs_key: false,
    },
    Provider {
        key: OWN_PROVIDER_KEY,
        label: CONFIGURE_YOUR_OWN,
        adapter: AdapterId::OpenAiCompat,
        base_url: "",
        needs_key: true,
    },
];

pub const OWN_PROVIDER_KEY: &str = "custom";

pub const CONFIGURE_YOUR_OWN: &str = "Want a provider you don't see on the list? Configure your own";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub key: String,
    pub label: String,
    pub adapter: AdapterId,
    pub base_url: String,
    pub needs_key: bool,
    pub own: bool,
}

impl Listed {
    pub fn runs_here(&self) -> bool {
        !self.needs_key
    }

    fn from_the_table(provider: &Provider) -> Listed {
        Listed {
            key: provider.key.to_string(),
            label: provider.label.to_string(),
            adapter: provider.adapter,
            base_url: provider.base_url.to_string(),
            needs_key: provider.needs_key,
            own: false,
        }
    }
}

pub fn own(config: Option<&crate::config::Config>) -> Vec<Listed> {
    let Some(tables) = config.and_then(|held| held.get("providers")).and_then(|entry| entry.node.as_table()) else {
        return Vec::new();
    };
    tables
        .iter()
        .filter(|(key, _)| find(key).is_none())
        .filter_map(|(key, entry)| {
            let fields = entry.node.as_table()?;
            let text = |name: &str| fields.get(name).and_then(|field| field.node.as_str()).map(str::to_string);
            let base_url = text("base_url").filter(|url| !url.trim().is_empty())?;
            Some(Listed {
                key: key.clone(),
                label: text("label").filter(|label| !label.trim().is_empty()).unwrap_or_else(|| key.clone()),
                adapter: text("adapter").and_then(|named| AdapterId::parse(&named)).unwrap_or(AdapterId::OpenAiCompat),
                needs_key: !is_on_this_machine(&base_url),
                base_url,
                own: true,
            })
        })
        .collect()
}

pub fn every_provider(config: Option<&crate::config::Config>) -> Vec<Listed> {
    let (configure, natives): (Vec<&Provider>, Vec<&Provider>) =
        PROVIDERS.iter().partition(|provider| provider.key == OWN_PROVIDER_KEY);
    natives
        .into_iter()
        .map(Listed::from_the_table)
        .chain(own(config))
        .chain(configure.into_iter().map(Listed::from_the_table))
        .collect()
}

pub fn find_listed(config: Option<&crate::config::Config>, key: &str) -> Option<Listed> {
    match find(key) {
        Some(native) => Some(Listed::from_the_table(native)),
        None => own(config).into_iter().find(|held| held.key == key),
    }
}

pub fn is_on_this_machine(base_url: &str) -> bool {
    reqwest::Url::parse(base_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .is_some_and(|host| matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]" | "::1"))
}

pub fn a_name_for_your_own(name: &str) -> Result<String, String> {
    if name.chars().any(|ch| ch.is_control() || crate::cli::ui::sanitize::reorders_or_hides(ch)) {
        return Err("The operator must give this provider a printable name without terminal controls or hidden text.".into());
    }
    if name.chars().count() > 80 { return Err("The operator must give this provider a name of at most 80 characters.".into()); }
    let mut key = String::new();
    for ch in name.trim().chars() {
        match ch {
            'a'..='z' | '0'..='9' | '_' => key.push(ch),
            'A'..='Z' => key.push(ch.to_ascii_lowercase()),
            _ if !key.ends_with('-') && !key.is_empty() => key.push('-'),
            _ => {}
        }
    }
    let key = key.trim_end_matches('-').to_string();
    if !key.bytes().any(|byte| byte.is_ascii_alphanumeric()) {
        return Err("a provider needs a name with a letter or a digit in it to be listed under".to_string());
    }
    if key.len() > 32 {
        return Err(format!("`{name}` is longer than a name this list holds. Use up to 32 letters and digits"));
    }
    if find(&key).is_some() {
        return Err(format!("`{key}` is already on the list. Choose it there, or give yours another name"));
    }
    Ok(key)
}

pub fn a_new_name_for_your_own(name: &str, config: Option<&crate::config::Config>) -> Result<String, String> {
    let key = a_name_for_your_own(name)?;
    if config.is_some_and(|config| config.get(&format!("providers.{key}")).is_some()) {
        return Err(format!("The provider key `{key}` is already configured. The operator can choose it from the list to edit it, or give the new provider another name. Nothing was replaced."));
    }
    Ok(key)
}

pub fn own_provider_lock(layout: &crate::storage::Layout) -> Result<crate::storage::lock::Guard, String> {
    let guard = crate::storage::lock::exclusive_within(&layout.root().join("provider-choice"), std::time::Duration::from_millis(100));
    if !guard.was_taken() { return Err("Another provider choice is being saved. The operator can retry after that save finishes; nothing was replaced.".into()); }
    Ok(guard)
}

pub fn new_provider_in(layout: &crate::storage::Layout, name: &str) -> Result<String, String> {
    let config = crate::config::load_for_the_daemon(layout.root()).map_err(|why| format!("The provider configuration cannot be read: {why}. The operator can run `resolute config check` and correct it; nothing was replaced."))?;
    a_new_name_for_your_own(name, Some(&config))
}

pub fn find(key: &str) -> Option<&'static Provider> {
    PROVIDERS.iter().find(|p| p.key == key)
}

pub struct Reached {
    pub base_url: Option<String>,
    pub its_own_address: bool,
    pub api_key: Option<String>,
    pub key_setting: Option<String>,
    pub served_by_the_model_table: bool,
}

pub fn the_model_table_serves(config: Option<&crate::config::Config>, model: &str) -> bool {
    config.and_then(|held| held.get("model.id")).and_then(|entry| entry.node.as_str()) == Some(model)
}

pub fn how_this_model_is_reached(config: Option<&crate::config::Config>, model: Option<&str>, key: &str) -> Reached {
    if !model.is_some_and(|model| the_model_table_serves(config, model)) {
        return how_a_model_is_reached(config, key);
    }
    let get = |path: &str| config.and_then(|held| held.get(path)).and_then(|entry| entry.node.as_str()).map(str::to_string).filter(|value| !value.trim().is_empty());
    let backend = get("model.backend").unwrap_or_else(|| key.to_string());
    let written = get("model.base_url");
    let its_own = match written {
        Some(_) => None,
        None => find(&backend).filter(|native| !native.base_url.is_empty()).map(the_address_it_ships),
    };
    let key_setting = get("model.api_key").map(|_| "model.api_key".to_string());
    Reached {
        its_own_address: its_own.is_some(),
        base_url: written.or(its_own),
        api_key: key_setting.as_deref().and_then(get),
        key_setting,
        served_by_the_model_table: true,
    }
}

pub fn how_a_model_is_reached(config: Option<&crate::config::Config>, key: &str) -> Reached {
    let get = |path: &str| config.and_then(|held| held.get(path)).and_then(|entry| entry.node.as_str()).map(str::to_string);
    let its_key = format!("providers.{key}.api_key");
    let written = get(&format!("providers.{key}.base_url"));
    let its_own = match written {
        Some(_) => None,
        None => find(key).filter(|native| !native.base_url.is_empty()).map(the_address_it_ships),
    };
    let key_setting = match (get(&its_key), &written) {
        (Some(_), _) => Some(its_key),
        (None, Some(_)) => None,
        (None, None) => {
            let shipped = find(key).map(|native| native.base_url.trim_end_matches('/'));
            let sent_to = get("model.base_url").map(|url| url.trim().trim_end_matches('/').to_string()).filter(|url| !url.is_empty());
            let sent_to_its_own = sent_to.as_deref().is_none_or(|url| Some(url) == shipped);
            (get("model.backend").as_deref() == Some(key) && sent_to_its_own && get("model.api_key").is_some()).then(|| "model.api_key".to_string())
        }
    };
    Reached {
        its_own_address: its_own.is_some(),
        base_url: written.or(its_own),
        api_key: key_setting.as_deref().and_then(get),
        key_setting,
        served_by_the_model_table: false,
    }
}

pub fn the_address_it_ships(provider: &Provider) -> String {
    #[cfg(test)]
    if let Some(at) = standing_in().lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(key, _)| *key == provider.key) {
        return at.1.clone();
    }
    provider.base_url.to_string()
}

#[cfg(test)]
fn standing_in() -> &'static std::sync::Mutex<Vec<(&'static str, String)>> {
    static HELD: std::sync::OnceLock<std::sync::Mutex<Vec<(&'static str, String)>>> = std::sync::OnceLock::new();
    HELD.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

#[cfg(test)]
pub(crate) struct StandIn {
    key: &'static str,
    _one: std::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl Drop for StandIn {
    fn drop(&mut self) {
        standing_in().lock().unwrap_or_else(|e| e.into_inner()).retain(|(key, _)| *key != self.key);
    }
}

#[cfg(test)]
pub(crate) fn stand_in_for(key: &'static str, at: String) -> StandIn {
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    standing_in().lock().unwrap_or_else(|e| e.into_inner()).push((key, at));
    StandIn { key, _one: one }
}

pub fn menu_lines(listed: &[Listed]) -> Vec<String> {
    listed
        .iter()
        .map(|provider| {
            if provider.key == OWN_PROVIDER_KEY {
                return provider.label.clone();
            }
            let note = match (provider.own, provider.runs_here()) {
                (true, true) => "yours, no key needed",
                (true, false) => "yours, API key",
                (false, true) => "no key needed",
                (false, false) => "API key",
            };
            format!("{:<38} {}", provider.label, note)
        })
        .collect()
}

pub fn endpoint_faults(config: &crate::config::Config) -> Vec<String> {
    let model = config
        .get("model.base_url")
        .and_then(|entry| entry.node.as_str())
        .filter(|url| !url.trim().is_empty())
        .and_then(|url| an_endpoint_this_build_can_call(url).err())
        .map(|why| format!("`model.base_url`: {why}, so the configured model cannot be reached."));
    let Some(entry) = config.get("providers") else {
        return model.into_iter().collect();
    };
    let crate::config::value::Node::Table(providers) = &entry.node else {
        return model.into_iter().collect();
    };
    model.into_iter().chain(providers
        .iter()
        .filter_map(|(name, entry)| {
            let base_url = match &entry.node {
                crate::config::value::Node::Table(fields) => fields.get("base_url").and_then(|e| e.node.as_str()),
                _ => None,
            };
            match base_url {
                Some(url) => an_endpoint_this_build_can_call(url).err().map(|why| {
                    format!("`providers.{name}.base_url`: {why}, so `{name}` cannot be reached.")
                }),
                None if find(name).is_none() => Some(format!(
                    "`providers.{name}` names no `base_url`, and `{name}` is not a provider this \
                     build knows an address for, so a request to it has nowhere to go."
                )),
                None => None,
            }
        }))
        .collect()
}

fn where_userinfo_ends(rest: &str) -> Option<(usize, bool)> {
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if let Some(at) = authority.rfind('@') {
        return Some((at, false));
    }
    let at = rest.rfind('@')?;
    let before = &rest[..at];
    let past_a_bracketed_host = if before.starts_with('[') { before.find(']').map_or(0, |end| end + 1) } else { 0 };
    let host_and_on = &before[past_a_bracketed_host..];
    let colon = host_and_on.find(':')?;
    if host_and_on.find(['/', '?', '#']).is_some_and(|path| path < colon) {
        return None;
    }
    let after_colon = &host_and_on[colon + 1..];
    let up_to = after_colon.split(['/', '?', '#']).next().unwrap_or_default();
    (!up_to.is_empty() && !up_to.chars().all(|c| c.is_ascii_digit())).then_some((at, true))
}

pub fn without_userinfo(address: &str) -> String {
    match address.split_once("://") {
        Some((scheme, rest)) => match where_userinfo_ends(rest) {
            Some((at, _)) => format!("{scheme}://{}", &rest[at + 1..]),
            None => address.to_string(),
        },
        None => address.to_string(),
    }
}

pub fn just_the_server(address: &str) -> String {
    let written = without_userinfo(address);
    match written.split_once("://") {
        Some((scheme, rest)) => format!("{scheme}://{}", rest.split(['/', '?', '#']).next().unwrap_or_default()),
        None => written.split(['/', '?', '#']).next().unwrap_or_default().to_string(),
    }
}

pub fn the_key_travels_in_clear_text_to(base_url: &str) -> Option<String> {
    let url = reqwest::Url::parse(base_url.trim()).ok()?;
    if !url.scheme().eq_ignore_ascii_case("http") {
        return None;
    }
    let host = url.host_str()?.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    let nearby_v4 = |ip: std::net::Ipv4Addr| ip.is_loopback() || ip.is_private() || ip.is_link_local() || (ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64);
    let nearby = match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => nearby_v4(ip),
        Ok(std::net::IpAddr::V6(ip)) => ip.is_loopback() || ip.segments()[0] & 0xfe00 == 0xfc00 || ip.segments()[0] & 0xffc0 == 0xfe80 || ip.to_ipv4_mapped().is_some_and(nearby_v4),
        Err(_) => !host.contains('.') || [".localhost", ".local", ".home.arpa", ".internal", ".lan"].iter().any(|suffix| host.ends_with(suffix)),
    };
    (!nearby).then_some(host)
}

pub fn an_endpoint_this_build_can_call(given: &str) -> Result<(), String> {
    if given.trim().split_once("://").and_then(|(_, rest)| where_userinfo_ends(rest)).is_some_and(|(_, unencoded)| unencoded) {
        return Err("a password in an address must have any `/`, `?` or `#` in it percent-encoded (`%2F`, `%3F`, `%23`)".to_string());
    }
    let written = without_userinfo(given.trim());
    let given = written.as_str();
    if given.is_empty() {
        return Err("an endpoint with nothing in it".to_string());
    }
    if given.chars().any(char::is_whitespace) {
        return Err(format!(
            "`{given}` carries a space, and an address does not"
        ));
    }
    let Some((scheme, rest)) = given.split_once("://") else {
        return Err(format!(
            "`{given}` names no scheme. An endpoint starts with `http://` or `https://`"
        ));
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return Err(format!(
            "`{scheme}` is not a scheme this build calls. It calls `http` and `https`"
        ));
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => host,
        Some((_, port)) if !port.chars().all(|c| c.is_ascii_digit()) => {
            return Err("the address's port is not a number".to_string());
        }
        _ => authority,
    };
    if host.is_empty() {
        return Err(format!("`{given}` names no host to reach"));
    }
    if host.chars().any(|c| matches!(c, '[' | ']' | '\\' | '"' | '\'')) && !host.starts_with('[') {
        return Err(format!("`{host}` is not a host name or an address"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn no_part_of_a_password_is_quoted_back_when_an_address_is_checked() {
        let at = '@';
        for typed in [format!("https://user:s3cretpw/x{at}models.example:1/v1"), format!("https://user:s3cretpw?x{at}models.example/v1"), format!("https://user:s3cretpw#x{at}models.example/v1"), format!("https://user:s3cretpw{at}models.example:x1/v1")] {
            let checked = super::an_endpoint_this_build_can_call(&typed);
            assert!(!format!("{checked:?}").contains("s3cretpw"), "checking `{typed}` quoted part of its password back: {checked:?}");
        }
    }

    #[test]
    fn an_at_sign_after_a_port_is_not_read_as_the_end_of_a_password() {
        for kept in ["https://models.example:8443/v1?contact=ops@corp.example", "http://[::1]:8080/x@y", "https://api.example/search?time=10:30&mail=me@corp.example"] {
            assert_eq!(super::without_userinfo(kept), kept, "an address with a port and an `@` in its path lost its host");
        }
        let refused = super::an_endpoint_this_build_can_call("https://user:pa/ss@models.example/v1");
        assert!(refused.as_ref().is_err_and(|why| !why.contains("pa/ss") && why.contains("percent-encoded")), "a password with an unencoded `/` was not refused plainly: {refused:?}");
    }

    #[test]
    fn a_failed_model_list_names_only_the_server_never_its_query() {
        let (at, key) = ('@', "api_key");
        assert_eq!(super::just_the_server(&format!("https://u:p{at}models.example:8/v1/models?{key}=SEKRIT#x")), "https://models.example:8");
        let failed = crate::gateway::catalog::fetch(&format!("http://127.0.0.1:1/v1?{key}=SEKRIT"), None, std::time::Duration::from_secs(2));
        let said = failed.err().map(|err| err.to_string()).unwrap_or_default();
        assert!(!said.is_empty(), "the control failed: nothing answers on port 1, so the fetch should have failed");
        assert!(!said.contains("SEKRIT"), "a failed model list printed the key the address carried in its query: {said}");
    }

    use super::*;

    #[test]
    fn keys_are_unique_because_they_name_a_config_table() {
        let mut keys: Vec<&str> = PROVIDERS.iter().map(|p| p.key).collect();
        keys.sort_unstable();
        let before = keys.len();
        keys.dedup();
        assert_eq!(
            keys.len(),
            before,
            "two providers share a [providers.<key>]"
        );
    }

    #[test]
    fn every_adapter_named_is_one_the_gateway_actually_has() {
        for provider in PROVIDERS {
            assert!(
                crate::gateway::ALL_ADAPTERS.contains(&provider.adapter),
                "{} names an adapter that does not exist",
                provider.key
            );
        }
    }

    #[test]
    fn local_runtimes_need_no_credential_and_hosted_ones_do() {
        for provider in PROVIDERS {
            let local_looking = provider.base_url.contains("localhost");
            assert_eq!(
                local_looking,
                provider.is_local(),
                "{} disagrees with itself about being local",
                provider.key
            );
        }
    }

    #[test]
    fn only_the_custom_row_ships_without_a_base_url() {
        for provider in PROVIDERS {
            if provider.key != OWN_PROVIDER_KEY {
                assert!(
                    provider.base_url.starts_with("http"),
                    "{} has no usable base_url",
                    provider.key
                );
            }
        }
    }

    #[test]
    fn the_menu_names_every_provider_and_leaves_the_numbering_to_the_chooser() {
        let listed = every_provider(None);
        let lines = menu_lines(&listed);
        assert_eq!(lines.len(), PROVIDERS.len());
        for (line, provider) in lines.iter().zip(&listed) {
            assert!(line.starts_with(&provider.label), "{line}");
        }
        assert_eq!(lines.last().map(String::as_str), Some(CONFIGURE_YOUR_OWN));
    }

    #[test]
    fn a_provider_the_operator_added_is_listed_before_configure_your_own() {
        let config = crate::config::from_str_for_test(
            "[providers.groq]\nlabel = \"Groq\"\nbase_url = \"https://api.groq.com/openai/v1\"\n\n\
             [providers.openai]\nbase_url = \"https://api.openai.com/v1\"\n",
        );
        let held = every_provider(Some(&config));
        let at = held.iter().position(|held| held.key == "groq").expect("the operator's provider is not listed");
        assert!(held[at].own && held[at].label == "Groq" && !held[at].runs_here(), "{:?}", held[at]);
        assert_eq!(held.last().map(|held| held.key.as_str()), Some(OWN_PROVIDER_KEY));
        assert_eq!(held.iter().filter(|held| held.key == "openai").count(), 1, "a native provider's table listed it twice");
        assert_eq!(find_listed(Some(&config), "groq").map(|held| held.adapter), Some(AdapterId::OpenAiCompat));
        assert!(every_provider(None).iter().all(|held| !held.own), "the control: nothing configured, nothing of yours");
    }

    #[test]
    fn a_name_for_your_own_is_refused_when_it_cannot_be_a_table_or_is_taken() {
        assert_eq!(a_name_for_your_own(" Groq "), Ok("groq".to_string()));
        assert_eq!(a_name_for_your_own("Together AI"), Ok("together-ai".to_string()));
        assert!(a_name_for_your_own("openai").is_err());
        assert!(a_name_for_your_own("OpenAI").is_err());
        assert!(a_name_for_your_own("").is_err());
        assert!(a_name_for_your_own("!!!").is_err());
    }
}
