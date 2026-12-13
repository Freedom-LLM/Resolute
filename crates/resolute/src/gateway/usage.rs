pub const PROVIDER_LABEL: &str = "(as reported by provider)";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub supports_per_request_cost: bool,
    pub supports_account_balance: bool,
}

pub fn capabilities(provider: &str) -> Capabilities {
    match provider {
        "openrouter" => Capabilities {
            supports_per_request_cost: true,
            supports_account_balance: true,
        },
        _ => Capabilities::default(),
    }
}

pub fn billing_endpoints(provider: &str) -> &'static [&'static str] {
    match provider {
        "openrouter" => &["/api/v1/credits", "/api/v1/key"],
        _ => &[],
    }
}

pub const NOT_REPORTED: &str = "not reported";

pub const CACHED_TOKENS: &str = "cached_tokens";
pub const CACHE_WRITE_TOKENS: &str = "cache_write_tokens";
pub const REASONING_TOKENS: &str = "reasoning_tokens";

pub fn token_count(count: Option<u64>) -> String {
    count
        .map(|count| count.to_string())
        .unwrap_or_else(|| NOT_REPORTED.into())
}

pub fn token_cell(count: Option<u64>) -> String {
    count.map(|count| count.to_string()).unwrap_or_else(|| "-".into())
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cost: Option<f64>,
    pub cached_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
}

pub fn the_model_that_serves(
    installed: &[crate::gateway::store::Entry],
    cfg: Option<&crate::config::Config>,
    declared: Option<&str>,
) -> Option<String> {
    let stored: Vec<String> = installed.iter().map(|e| e.manifest.id.clone()).collect();
    declared
        .map(str::to_string)
        .or(match crate::cli::models::starting_model(cfg, &stored) {
            crate::cli::models::StartingModel::Chosen(id) => Some(id),
            _ => None,
        })
        .or_else(|| cfg.and_then(|c| c.get("model.id")).and_then(|e| e.node.as_str()).map(str::to_string))
}

pub fn who_serves(
    layout: &crate::storage::Layout,
    cfg: Option<&crate::config::Config>,
    declared: Option<&str>,
) -> (String, String) {
    let (installed, _) = crate::gateway::store::scan(&layout.models());
    let configured = cfg
        .and_then(|c| c.get("model.id"))
        .and_then(|e| e.node.as_str())
        .map(str::to_string);
    let Some(model) = the_model_that_serves(&installed, cfg, declared) else {
        return (String::new(), String::new());
    };
    if configured.as_deref() != Some(model.as_str())
        && let Some(entry) = installed.iter().find(|e| e.manifest.id == model)
    {
        return (entry.manifest.backend.clone(), entry.manifest.config_key.clone());
    }
    if configured.as_deref() == Some(model.as_str()) {
        let provider = cfg
            .and_then(|c| c.get("model.backend"))
            .and_then(|e| e.node.as_str())
            .unwrap_or_default()
            .to_string();
        let adapter = crate::cli::providers::find_listed(cfg, &provider)
            .map(|listed| listed.adapter.as_str().to_string())
            .unwrap_or_default();
        return (adapter, provider);
    }
    (String::new(), String::new())
}

pub fn self_hosted(adapter: &str, provider: &str) -> bool {
    if !is_a_local_backend(adapter, provider) { return false; }
    let config = match crate::config::held::held_now() {
        Some((_, config)) => config,
        None => match crate::cli::display_redaction::display_configuration() {
            Ok(config) => config,
            Err(_) => return false,
        },
    };
    self_hosted_in(adapter, provider, Some(&config))
}

fn is_a_local_backend(adapter: &str, provider: &str) -> bool {
    adapter == crate::gateway::AdapterId::LlamaCpp.as_str() || crate::cli::providers::find(provider).is_some_and(crate::cli::providers::Provider::is_local)
}

pub fn self_hosted_at(adapter: &str, provider: &str, endpoint: &str) -> bool {
    is_a_local_backend(adapter, provider) && endpoint_is_on_the_operators_network(endpoint)
}

pub fn self_hosted_in(adapter: &str, provider: &str, config: Option<&crate::config::Config>) -> bool {
    if !is_a_local_backend(adapter, provider) { return false; }
    let key = if provider.is_empty() && adapter == crate::gateway::AdapterId::LlamaCpp.as_str() { "llamacpp" } else { provider };
    let configured = config.and_then(|config| {
        config.get(&format!("providers.{key}.base_url")).or_else(|| {
            let legacy = config.get("model.backend").and_then(|entry| entry.node.as_str());
            (legacy == Some(key) || (provider.is_empty() && legacy == Some(adapter))).then(|| config.get("model.base_url").filter(|entry| entry.node.as_str().is_some_and(|url| !url.trim().is_empty()))).flatten()
        })
    });
    let endpoint = match configured {
        Some(entry) => entry.node.as_str(),
        None => crate::cli::providers::find(key).map(|provider| provider.base_url),
    };
    endpoint.is_some_and(endpoint_is_on_the_operators_network)
}

pub fn self_hosted_serving(adapter: &str, provider: &str, model: &str, config: Option<&crate::config::Config>) -> bool {
    if !crate::cli::providers::the_model_table_serves(config, model) {
        return self_hosted_in(adapter, provider, config);
    }
    is_a_local_backend(adapter, provider)
        && crate::cli::providers::how_this_model_is_reached(config, Some(model), provider).base_url.is_some_and(|endpoint| endpoint_is_on_the_operators_network(&endpoint))
}

fn endpoint_is_on_the_operators_network(endpoint: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(endpoint) else { return false; };
    if !matches!(url.scheme(), "http" | "https") { return false; }
    let Some(host) = url.host_str() else { return false; };
    if host == "localhost" || host.ends_with(".localhost") { return true; }
    match host.trim_start_matches('[').trim_end_matches(']').parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        Ok(std::net::IpAddr::V6(ip)) => ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
        Err(_) => false,
    }
}

pub const SELF_HOSTED_NOTE: &str =
    "Self-hosted backend: no API cost. Compute cost is the operator's infrastructure.";

pub const NO_PER_REQUEST_COST: &str = "Per-request cost not available for this backend";

pub const NO_ACCOUNT_BALANCE: &str = "Account balance not available for this backend";

pub fn as_the_provider_wrote(cost: f64) -> String {
    let written = format!("{cost:.12}");
    let trimmed = if written.contains('.') { written.trim_end_matches('0').trim_end_matches('.') } else { written.as_str() };
    match trimmed.split_once('.') {
        Some((whole, fraction)) if fraction.len() < 2 => format!("{whole}.{fraction:0<2}"),
        None => format!("{trimmed}.00"),
        _ => trimmed.to_string(),
    }
}

pub fn render_cost(cost: Option<f64>, adapter: &str, provider: &str) -> String {
    if self_hosted(adapter, provider) && !cost.is_some_and(|cost| cost > 0.0) {
        return SELF_HOSTED_NOTE.to_string();
    }
    match cost {
        Some(cost) => format!("${} {PROVIDER_LABEL}", as_the_provider_wrote(cost)),
        None => NO_PER_REQUEST_COST.to_string(),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Count {
    pub known: u64,
    pub reported: usize,
    pub missing: usize,
}

impl Count {
    pub fn collect(values: impl Iterator<Item = Option<u64>>, expected: usize) -> Self {
        let mut result = Self::default();
        let mut seen = 0;
        for value in values {
            seen += 1;
            match value {
                Some(value) => {
                    result.known = result.known.saturating_add(value);
                    result.reported += 1;
                }
                None => result.missing += 1,
            }
        }
        result.missing += expected.saturating_sub(seen);
        result
    }
    pub fn merge(values: impl Iterator<Item = Self>) -> Self {
        values.fold(Self::default(), |a, b| Self {
            known: a.known.saturating_add(b.known),
            reported: a.reported + b.reported,
            missing: a.missing + b.missing,
        })
    }
    pub fn value(self) -> Option<u64> {
        (self.reported > 0).then_some(self.known)
    }
    pub fn said(self) -> String {
        match (self.reported, self.missing) {
            (0, _) => {
                if self.missing == 0 {
                    NOT_REPORTED.into()
                } else {
                    format!("{NOT_REPORTED} ({} parts unknown)", self.missing)
                }
            }
            (_, 0) => self.known.to_string(),
            _ => format!("{} known ({} parts unknown)", self.known, self.missing),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Money {
    pub known: f64,
    pub reported: usize,
    pub missing: usize,
}
impl Money {
    pub fn collect(values: impl Iterator<Item = Option<f64>>) -> Self {
        values.fold(Self::default(), |mut a, b| {
            match b {
                Some(value) => {
                    a.known += value;
                    a.reported += 1;
                }
                None => a.missing += 1,
            };
            a
        })
    }
    pub fn merge(values: impl Iterator<Item = Self>) -> Self {
        values.fold(Self::default(), |a, b| Self {
            known: a.known + b.known,
            reported: a.reported + b.reported,
            missing: a.missing + b.missing,
        })
    }
    pub fn value(self) -> Option<f64> {
        (self.reported > 0).then_some(self.known)
    }
    pub fn said(self, adapter: &str, provider: &str) -> String {
        if self_hosted(adapter, provider) && self.known > 0.0 {
            return format!("${} {PROVIDER_LABEL} for the priced parts; {SELF_HOSTED_NOTE}", as_the_provider_wrote(self.known));
        }
        if self.missing == 0 || self_hosted(adapter, provider) {
            return render_cost(self.value(), adapter, provider);
        }
        if self.reported == 0 {
            return format!("{NO_PER_REQUEST_COST}; {} calls unpriced", self.missing);
        }
        format!("${} known {PROVIDER_LABEL}; {} calls unpriced", as_the_provider_wrote(self.known), self.missing)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionUsage {
    pub session_id: String,
    pub model: String,
    pub adapter: String,
    pub provider: String,
    pub turns: u32,
    pub auxiliary_indices: Vec<usize>,
    pub usage: Vec<Usage>,
    pub served_by: Vec<String>,
    pub not_whole: Option<String>,
}

impl SessionUsage {
    pub fn count_summary(&self, field: &str) -> Count {
        Count::collect(
            self.usage.iter().map(|u| match field {
                "prompt_tokens" => u.prompt_tokens,
                "completion_tokens" => u.completion_tokens,
                "cached_tokens" => u.cached_tokens,
                "cache_write_tokens" => u.cache_write_tokens,
                "reasoning_tokens" => u.reasoning_tokens,
                _ => u.total_tokens,
            }),
            self.turns as usize + self.auxiliary_indices.len(),
        )
    }
    pub fn token_completeness(&self) -> std::collections::BTreeMap<&'static str, Count> {
        [
            "prompt_tokens",
            "completion_tokens",
            "total_tokens",
            "cached_tokens",
            "cache_write_tokens",
            "reasoning_tokens",
        ]
        .into_iter()
        .map(|field| (field, self.count_summary(field)))
        .collect()
    }
    pub fn prompt_tokens(&self) -> Option<u64> {
        self.count_summary("prompt_tokens").value()
    }
    pub fn completion_tokens(&self) -> Option<u64> {
        self.count_summary("completion_tokens").value()
    }
    pub fn cached_tokens(&self) -> Option<u64> {
        self.count_summary("cached_tokens").value()
    }
    pub fn cache_write_tokens(&self) -> Option<u64> {
        self.count_summary("cache_write_tokens").value()
    }
    pub fn reasoning_tokens(&self) -> Option<u64> {
        self.count_summary("reasoning_tokens").value()
    }
    pub fn total_tokens(&self) -> Option<u64> {
        self.count_summary("total_tokens").value()
    }
    pub fn money(&self) -> Money {
        if self_hosted(&self.adapter, &self.provider) {
            return Money::collect(
                self.usage
                    .iter()
                    .enumerate()
                    .filter(|(at, _)| self.auxiliary_indices.contains(at))
                    .map(|(_, u)| u.cost),
            );
        }
        let mut money = Money::collect(self.usage.iter().map(|u| u.cost));
        money.missing +=
            (self.turns as usize + self.auxiliary_indices.len()).saturating_sub(self.usage.len());
        money
    }
    pub fn cost(&self) -> Option<f64> {
        self.money().value()
    }
    pub fn unreported_turns(&self) -> usize {
        let known = self
            .usage
            .iter()
            .enumerate()
            .filter(|(index, u)| {
                !self.auxiliary_indices.contains(index)
                    && u.prompt_tokens.is_some()
                    && u.completion_tokens.is_some()
            })
            .count();
        (self.turns as usize).saturating_sub(known)
    }
    fn token_line(&self, label: &str, _count: Option<u64>) -> String {
        let field = match label {
            "Prompt tokens" => "prompt_tokens",
            "Completion tokens" => "completion_tokens",
            "Cached tokens" => "cached_tokens",
            "Cache write tokens" => "cache_write_tokens",
            "Reasoning tokens" => "reasoning_tokens",
            _ => "total_tokens",
        };
        format!("{label}: {}", self.count_summary(field).said())
    }

    fn why_a_count_is_missing(&self, counts: &[Option<u64>]) -> String {
        if counts.iter().all(Option::is_some) {
            return String::new();
        }
        match crate::gateway::AdapterId::parse(&self.adapter)
            .map(crate::gateway::AdapterCapabilities::for_adapter)
            .and_then(|capabilities| capabilities.usage_notice())
        {
            Some(notice) => format!("{notice}\n"),
            None => String::new(),
        }
    }

    pub fn render(&self) -> String {
        let counted = [
            self.prompt_tokens(),
            self.completion_tokens(),
            self.cached_tokens(),
            self.cache_write_tokens(),
            self.reasoning_tokens(),
            self.total_tokens(),
        ];
        format!(
            "Session {} - Usage {PROVIDER_LABEL}\n\
             ==================================================\n\
             Model: {}\n\
             Total turns: {}\n\
             {}\n\
             {}\n\
             {}\n\
             {}\n\
             {}\n\
             {}\n\
             {}Cost: {}\n",
            self.session_id,
            self.model,
            self.turns,
            self.token_line("Prompt tokens", self.prompt_tokens()),
            self.token_line("Completion tokens", self.completion_tokens()),
            self.token_line("Cached tokens", self.cached_tokens()),
            self.token_line("Cache write tokens", self.cache_write_tokens()),
            self.token_line("Reasoning tokens", self.reasoning_tokens()),
            self.token_line("Total tokens", self.total_tokens()),
            self.why_a_count_is_missing(&counted),
            self.money().said(&self.adapter, &self.provider)
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Session,
    Mcp,
}

impl Category {
    pub fn as_str(self) -> &'static str {
        match self {
            Category::Session => "session",
            Category::Mcp => "mcp",
        }
    }

    pub fn parse(raw: &str) -> Option<Category> {
        match raw {
            "session" => Some(Category::Session),
            "mcp" => Some(Category::Mcp),
            _ => None,
        }
    }

    pub const ALL: &'static [Category] = &[Category::Session, Category::Mcp];

    pub fn names() -> String {
        Category::ALL
            .iter()
            .map(|c| c.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct McpRecord {
    pub server: String,
    pub relayed_to: Option<String>,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub cost: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct McpSpend {
    pub records: Vec<McpRecord>,
    pub relays: u32,
}

impl McpSpend {
    pub fn is_empty(&self) -> bool {
        self.records.is_empty() && self.relays == 0
    }

    pub fn served_here(&self) -> u32 {
        self.records
            .iter()
            .filter(|r| r.relayed_to.is_none())
            .count() as u32
    }

    pub fn relayed(&self) -> u32 {
        self.records
            .iter()
            .filter(|r| r.relayed_to.is_some())
            .count() as u32
    }

    pub fn count_summary(&self, field: &str) -> Count {
        match field {
            "prompt_tokens" => Count::collect(
                self.records.iter().map(|r| r.prompt_tokens),
                self.records.len(),
            ),
            "completion_tokens" => Count::collect(
                self.records.iter().map(|r| r.completion_tokens),
                self.records.len(),
            ),
            _ => Count::collect(
                self.records
                    .iter()
                    .flat_map(|r| [r.prompt_tokens, r.completion_tokens]),
                2 * self.records.len(),
            ),
        }
    }
    pub fn token_completeness(&self) -> std::collections::BTreeMap<&'static str, Count> {
        ["prompt_tokens", "completion_tokens", "total_tokens"]
            .into_iter()
            .map(|field| (field, self.count_summary(field)))
            .collect()
    }
    fn tokens_counted(&self, field: &str) -> Option<u64> {
        if self.records.is_empty() {
            return Some(0);
        }
        self.count_summary(field).value()
    }
    pub fn prompt_tokens(&self) -> Option<u64> {
        self.tokens_counted("prompt_tokens")
    }
    pub fn completion_tokens(&self) -> Option<u64> {
        self.tokens_counted("completion_tokens")
    }
    pub fn total_tokens(&self) -> Option<u64> {
        self.tokens_counted("total_tokens")
    }
    pub fn money(&self) -> Money {
        Money::collect(self.records.iter().map(|r| r.cost))
    }
    pub fn cost(&self) -> Option<f64> {
        self.money().value()
    }

    pub fn by_server(&self) -> std::collections::BTreeMap<String, McpSpend> {
        let mut out: std::collections::BTreeMap<String, McpSpend> =
            std::collections::BTreeMap::new();
        for record in &self.records {
            out.entry(record.server.clone())
                .or_default()
                .records
                .push(record.clone());
        }
        out
    }
}

impl serde::Serialize for Count {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut fields = serializer.serialize_struct("Count", 3)?;
        fields.serialize_field("known", &self.known)?;
        fields.serialize_field("reported", &self.reported)?;
        fields.serialize_field("missing", &self.missing)?;
        fields.end()
    }
}

impl serde::Serialize for Money {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut fields = serializer.serialize_struct("Money", 3)?;
        fields.serialize_field("known", &self.known)?;
        fields.serialize_field("reported", &self.reported)?;
        fields.serialize_field("missing", &self.missing)?;
        fields.end()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn auxiliary_and_unknown_parts_keep_known_usage_without_changing_turn_counts() {
        let mut spend = SessionUsage { turns:1, usage:vec![Usage { prompt_tokens:Some(100), completion_tokens:Some(20), total_tokens:Some(120), cost:Some(1.0), ..Default::default() }, Usage { prompt_tokens:Some(10), completion_tokens:Some(2), total_tokens:Some(12), cost:Some(0.2), ..Default::default() }], auxiliary_indices:vec![1], ..Default::default() };
        assert_eq!(spend.prompt_tokens(), Some(110));
        assert_eq!(spend.total_tokens(), Some(132));
        assert_eq!(spend.unreported_turns(), 0);
        spend.usage.push(Usage::default()); spend.turns += 1;
        assert_eq!(spend.total_tokens(), Some(132));
        assert_eq!(spend.unreported_turns(), 1);
        assert_eq!(spend.count_summary("total_tokens").missing, 1);
        assert!(spend.render().contains("unknown"));
        assert!((spend.cost().unwrap() - 1.2).abs() < 0.00001);
        assert_eq!(spend.money().missing, 1);
        let mcp = McpSpend { records:vec![McpRecord { prompt_tokens:Some(5), cost:Some(0.5), ..Default::default() }, McpRecord::default()], ..Default::default() };
        assert_eq!(mcp.prompt_tokens(), Some(5));
        assert_eq!(mcp.money().missing, 1);
        assert!(mcp.count_summary("total_tokens").missing > 0);
    }

    use super::*;

    #[test]
    fn unreported_usage_and_reported_zero_have_distinct_renderings() {
        let mut session = SessionUsage { turns: 1, ..SessionUsage::default() };
        let silent = session.render();
        assert!(
            silent.contains(&format!("Prompt tokens: {NOT_REPORTED}")),
            "a turn the provider said nothing about renders as a count:\n{silent}"
        );
        assert_eq!(session.unreported_turns(), 1);
        session.usage.push(Usage {
            prompt_tokens: Some(0), completion_tokens: Some(0), total_tokens: Some(0),
            cached_tokens: Some(0), cache_write_tokens: Some(0), reasoning_tokens: Some(0),
            ..Usage::default()
        });
        let zero = session.render();
        assert!(
            zero.contains("Prompt tokens: 0"),
            "a provider that reported zero renders as one that reported nothing:\n{zero}"
        );
        assert!(
            !zero.contains(NOT_REPORTED),
            "a session every turn of which reported still says something was not \
             reported:\n{zero}"
        );
        assert!(
            zero.contains("Cached tokens: 0"),
            "a provider that reported no cache hit renders as one that said \
             nothing about caching:\n{zero}"
        );
        assert_eq!(session.unreported_turns(), 0);
        assert_eq!(token_cell(None), "-");
        assert_eq!(token_cell(Some(0)), "0");
    }

    #[test]
    fn a_provider_that_counts_tokens_and_says_nothing_of_caching_is_not_read_as_zero() {
        let mut session = SessionUsage { turns: 1, ..SessionUsage::default() };
        session.usage.push(Usage {
            prompt_tokens: Some(9), completion_tokens: Some(3), total_tokens: Some(12),
            ..Usage::default()
        });
        let said = session.render();
        assert!(said.contains("Prompt tokens: 9"), "{said}");
        for label in ["Cached tokens", "Cache write tokens", "Reasoning tokens"] {
            assert!(
                said.contains(&format!("{label}: {NOT_REPORTED}")),
                "`{label}` is a count this provider never gave, and it reads as a \
                 number the operator can act on:\n{said}"
            );
        }
    }

    fn usage(cost: Option<f64>) -> Usage {
        Usage {
            prompt_tokens: Some(1000),
            completion_tokens: Some(200),
            total_tokens: Some(1200),
            cached_tokens: Some(500),
            cost,
            ..Usage::default()
        }
    }

    fn session(adapter: &str, costs: &[Option<f64>]) -> SessionUsage {
        SessionUsage {
            session_id: "s_9f2c".into(),
            model: "claude-sonnet-4".into(),
            adapter: adapter.into(),
            provider: String::new(),
            turns: costs.len() as u32,
            auxiliary_indices: Vec::new(),
            usage: costs.iter().map(|c| usage(*c)).collect(),
            served_by: Vec::new(),
            not_whole: None,
        }
    }

    #[test]
    fn an_mcp_request_with_no_reported_usage_is_not_counted_as_zero() {
        let record = |prompt: Option<u64>| McpRecord {
            server: "sampler".into(),
            relayed_to: None,
            prompt_tokens: prompt,
            completion_tokens: prompt,
            cost: None,
        };
        let spend = McpSpend {
            records: vec![record(Some(10)), record(None)],
            relays: 0,
        };
        assert_eq!(spend.prompt_tokens(), Some(10));
        assert_eq!(spend.count_summary("total_tokens").missing, 2);
        assert!(spend.count_summary("total_tokens").said().contains("unknown"));
        let reported = McpSpend {
            records: vec![record(Some(10)), record(Some(5))],
            relays: 0,
        };
        assert_eq!(reported.total_tokens(), Some(30));
    }

    #[test]
    fn a_cost_is_shown_as_the_provider_wrote_it_and_never_rounded() {
        assert_eq!(as_the_provider_wrote(0.0234), "0.0234");
        assert_eq!(as_the_provider_wrote(0.000137), "0.000137");
        assert_eq!(as_the_provider_wrote(12.5), "12.50");
        assert_eq!(as_the_provider_wrote(3.0), "3.00");
        assert!(render_cost(Some(0.0234), "openai_compat", "").starts_with("$0.0234 "));
    }

    #[test]
    fn only_the_provider_that_reports_cost_is_declared_to() {
        assert_eq!(capabilities("openai_compat"), Capabilities::default());
        assert_eq!(capabilities("openai"), Capabilities::default());
        assert_eq!(capabilities("deepseek"), Capabilities::default());
        assert_eq!(
            capabilities("openrouter"),
            Capabilities {
                supports_per_request_cost: true,
                supports_account_balance: true
            }
        );
        assert_eq!(capabilities("anthropic"), Capabilities::default());
        assert_eq!(capabilities("google_gemini"), Capabilities::default());
        assert_eq!(capabilities("llama_cpp"), Capabilities::default());
    }

    #[test]
    fn an_unknown_endpoint_defaults_to_no_capability() {
        let unknown = capabilities("some-custom-endpoint");
        assert!(!unknown.supports_per_request_cost);
        assert!(!unknown.supports_account_balance);
    }

    #[test]
    fn only_openrouter_has_a_billing_endpoint() {
        assert_eq!(
            billing_endpoints("openrouter"),
            &["/api/v1/credits", "/api/v1/key"]
        );
        assert!(billing_endpoints("openai").is_empty());
        assert!(billing_endpoints("anthropic").is_empty());
        assert!(billing_endpoints("llama_cpp").is_empty());
    }

    #[test]
    fn a_cost_the_provider_did_not_report_is_not_computed() {
        assert_eq!(render_cost(None, "anthropic", ""), NO_PER_REQUEST_COST);
    }

    #[test]
    fn an_unreported_cost_is_not_zero() {
        let rendered = render_cost(None, "anthropic", "");
        assert!(!rendered.contains("$0"), "{rendered}");
        assert!(!rendered.contains("0.00"), "{rendered}");
    }

    #[test]
    fn every_cost_display_carries_the_label() {
        assert!(render_cost(Some(0.78), "anthropic", "").contains(PROVIDER_LABEL));
        assert_eq!(
            render_cost(Some(0.78), "anthropic", ""),
            "$0.78 (as reported by provider)"
        );
    }

    #[test]
    fn the_session_render_labels_itself_too() {
        let rendered = session("anthropic", &[Some(0.39), Some(0.39)]).render();
        assert!(rendered.contains(PROVIDER_LABEL));
        assert!(rendered.contains("Cost: $0.78"));
    }

    #[test]
    fn a_session_with_one_unpriced_call_keeps_the_known_total() {
        let mixed = session("anthropic", &[Some(0.39), None]);
        assert_eq!(mixed.cost(), Some(0.39));
        assert!(mixed.render().contains("1 calls unpriced"));
    }

    #[test]
    fn token_counts_still_total_when_cost_does_not() {
        let mixed = session("anthropic", &[Some(0.39), None]);
        assert_eq!(mixed.prompt_tokens(), Some(2000));
        assert_eq!(mixed.total_tokens(), Some(2400));
        assert_eq!(mixed.cached_tokens(), Some(1000));
    }

    #[test]
    fn a_session_with_no_turns_reports_no_cost() {
        assert_eq!(session("anthropic", &[]).cost(), None);
    }

    #[test]
    fn a_named_local_backend_at_a_public_endpoint_does_not_claim_free_answers() {
        for provider in ["ollama", "llamacpp", "lmstudio", "vllm"] {
            let config = crate::config::from_str_for_test(&format!("[providers.{provider}]\nbase_url = \"https://billed.example.test/v1\"\n"));
            crate::cli::display_redaction::with_configuration(config, || {
                assert!(!self_hosted("openai_compat", provider), "{provider}'s public endpoint was called self-hosted");
                assert_eq!(crate::cli::ui::cost::Display::of("openai_compat", provider, None), crate::cli::ui::cost::Display::Unavailable);
                assert_eq!(render_cost(None, "openai_compat", provider), NO_PER_REQUEST_COST);
                assert!(render_cost(Some(0.25), "openai_compat", provider).contains("$0.25"));
            });
        }
    }

    #[test]
    fn the_endpoint_classification_keeps_local_controls_and_rejects_lookalikes() {
        for endpoint in ["http://localhost:8000/v1", "http://127.0.0.2/v1", "http://192.168.0.2/v1", "http://[::1]/v1", "http://[fd00::2]/v1"] {
            assert!(endpoint_is_on_the_operators_network(endpoint), "the local control is not recognized: {endpoint}");
        }
        for endpoint in ["https://localhost.example.test/v1", "https://billed.example.test/v1", "http://198.51.100.2/v1", "", "not an endpoint"] {
            assert!(!endpoint_is_on_the_operators_network(endpoint), "an unknown or public endpoint was called local: {endpoint}");
        }
        let remote = crate::config::from_str_for_test("[model]\nbackend = \"llamacpp\"\nbase_url = \"https://billed.example.test/v1\"\n");
        assert!(!self_hosted_in("llama_cpp", "", Some(&remote)));
        let empty = crate::config::from_str_for_test("[providers.ollama]\nbase_url = \"\"\n");
        assert!(!self_hosted_in("openai_compat", "ollama", Some(&empty)));
        let legacy_empty = crate::config::from_str_for_test("[model]\nbackend = \"ollama\"\nbase_url = \"\"\n");
        assert!(self_hosted_in("openai_compat", "ollama", Some(&legacy_empty)));
        let other = crate::config::from_str_for_test("[model]\nbackend = \"openai_compat\"\nbase_url = \"https://billed.example.test/v1\"\n");
        assert!(self_hosted_in("openai_compat", "vllm", Some(&other)), "an unrelated legacy connection replaced the named provider's endpoint");
    }

    #[test]
    fn a_self_hosted_backend_reports_no_api_cost_and_estimates_nothing() {
        assert!(self_hosted("llama_cpp", ""));
        for provider in ["ollama", "llamacpp", "lmstudio", "vllm"] {
            assert!(self_hosted("openai_compat", provider), "{provider}");
        }
        for provider in ["openrouter", "openai", "custom", ""] {
            assert!(!self_hosted("openai_compat", provider), "{provider}");
        }
        assert_eq!(render_cost(None, "llama_cpp", ""), SELF_HOSTED_NOTE);
        assert_eq!(render_cost(Some(0.5), "openai_compat", "ollama"), "$0.50 (as reported by provider)");
        assert!(SELF_HOSTED_NOTE.contains("operator's infrastructure"));
    }

    #[test]
    fn a_self_hosted_session_counts_its_priced_searches_and_not_its_local_model() {
        let local_turn = Usage { cost: Some(0.5), ..Default::default() };
        let search = Usage { cost: Some(0.01), ..Default::default() };
        let session = SessionUsage { adapter: "openai_compat".into(), provider: "ollama".into(), turns: 1, auxiliary_indices: vec![1], usage: vec![local_turn, search], ..Default::default() };
        let said = session.money().said(&session.adapter, &session.provider);
        assert!(said.contains("$0.01") && said.contains(SELF_HOSTED_NOTE), "{said}");
        assert!(!said.contains("0.51") && !said.contains("0.50"), "a local model's own reported cost was counted: {said}");
        let only_local = SessionUsage { adapter: "openai_compat".into(), provider: "ollama".into(), turns: 1, usage: vec![local_turn], ..Default::default() };
        assert_eq!(only_local.money().said(&only_local.adapter, &only_local.provider), SELF_HOSTED_NOTE, "control: a purely local session is not shown as the note alone");
    }

    #[test]
    fn a_self_hosted_current_backend_keeps_an_accumulated_known_cost() {
        assert_eq!(render_cost(Some(1.23), "llama_cpp", ""), "$1.23 (as reported by provider)");
    }

    #[test]
    fn the_unavailable_messages_are_the_declared_strings() {
        assert_eq!(
            NO_PER_REQUEST_COST,
            "Per-request cost not available for this backend"
        );
        assert_eq!(
            NO_ACCOUNT_BALANCE,
            "Account balance not available for this backend"
        );
    }

    #[test]
    fn the_usage_object_is_stored_verbatim() {
        let u = Usage {
            prompt_tokens: Some(1234),
            completion_tokens: Some(567),
            total_tokens: Some(1801),
            cost: Some(0.0234),
            cached_tokens: Some(800),
            cache_write_tokens: None,
            reasoning_tokens: None,
        };
        assert_eq!(u.total_tokens, Some(1801));
        assert_eq!(u.cost, Some(0.0234));
        assert_eq!(u.cached_tokens, Some(800));
    }
}
