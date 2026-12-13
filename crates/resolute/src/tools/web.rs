mod search_auto;

use crate::config::Config;
use crate::security::egress::{Allowlist, Decision, Egress};

use serde_json::{Map, Value, json};
use std::path::Path;
use std::time::Duration;

pub struct SearchProvider {
    pub id: &'static str,
    pub label: &'static str,
    pub needs_key: bool,
    pub needs_base_url: bool,
    pub cost: &'static str,
}

pub static PROVIDERS: &[SearchProvider] = &[
    SearchProvider {
        id: "tavily",
        label: "Tavily",
        needs_key: true,
        needs_base_url: false,
        cost: "1,000 searches/month free, no card",
    },
    SearchProvider {
        id: "exa",
        label: "Exa",
        needs_key: true,
        needs_base_url: false,
        cost: "$10/month in credits free, no card",
    },
    SearchProvider {
        id: "parallel",
        label: "Parallel",
        needs_key: true,
        needs_base_url: false,
        cost: "$5/month in credits free, then $0.005 per search",
    },
    SearchProvider {
        id: "firecrawl",
        label: "Firecrawl",
        needs_key: true,
        needs_base_url: false,
        cost: "500-1,000 credits once, then $16/month",
    },
    SearchProvider {
        id: "brave",
        label: "Brave Search",
        needs_key: true,
        needs_base_url: false,
        cost: "metered, card required",
    },
    SearchProvider {
        id: "searxng",
        label: "SearXNG (self-hosted)",
        needs_key: false,
        needs_base_url: true,
        cost: "free, unlimited - you run the instance",
    },
];

pub fn provider(id: &str) -> Option<&'static SearchProvider> {
    PROVIDERS.iter().find(|p| p.id == id)
}

#[derive(Clone)]
struct Settings {
    redactor: crate::sandbox::redaction::Redactor,
    provider: String,
    base_url: Option<String>,
    api_key: Option<String>,
    timeout: Duration,
    turn_bound: bool,
    max_content_bytes: usize,
    user_agent: String,
    allowlist: Allowlist,
    read_idle: Duration,
    connect: Duration,
}

const WEB_READ_IDLE: Duration = Duration::from_secs(120);

pub const WEB_TOTAL: Duration = Duration::from_secs(120);

const WEB_CONNECT: Duration = Duration::from_secs(30);

const THE_LONGEST_WEB_TOTAL: Duration = Duration::from_secs(300);

impl Settings {
    fn load(cwd: &Path) -> Result<Settings, String> {
        let config = crate::config::held::for_the_session(cwd)
            .map_err(|e| format!("web: configuration is not loadable: {e}"))?;
        Ok(Settings::from_config(&config).within_the_turn())
    }

    fn within_the_turn(self) -> Settings {
        let Some(left) = crate::sandbox::kill::turn_deadline_of_this_thread()
            .map(|deadline| deadline.saturating_duration_since(std::time::Instant::now()))
            .filter(|left| self.timeout.is_zero() || *left < self.timeout)
        else {
            return self;
        };
        Settings {
            timeout: left.max(Duration::from_millis(1)),
            turn_bound: true,
            ..self
        }
    }

    fn unanswered(&self, error: &reqwest::Error) -> String {
        self.unanswered_by(error, "the page", "the site")
    }

    fn search_unanswered(&self, error: &reqwest::Error) -> String {
        self.unanswered_by(error, "the search provider", "the search provider")
    }

    fn unanswered_by(&self, error: &reqwest::Error, asked: &str, dialed: &str) -> String {
        let mut categories = vec![if error.is_timeout() { "request timed out" }
            else if error.is_connect() { "connection failed" }
            else if error.is_body() { "response body failed" }
            else if error.is_decode() { "response decoding failed" }
            else if error.is_builder() { "request construction failed" }
            else { "request failed" }];
        let mut cause = std::error::Error::source(error);
        for _ in 0..32 {
            let Some(source) = cause else { break; };
            let text = source.to_string().to_ascii_lowercase();
            let category = if source.downcast_ref::<std::io::Error>().is_some_and(|error| error.kind() == std::io::ErrorKind::ConnectionRefused) || text.contains("connection refused") {
                Some("connection refused")
            } else if text.contains("dns error") || text.contains("failed to lookup") || text.contains("name resolution") {
                Some("DNS lookup failed")
            } else if text.contains("certificate") || text.contains("tls") {
                Some("TLS connection failed")
            } else if text.contains("timed out") {
                Some("request timed out")
            } else { None };
            if let Some(category) = category && !categories.contains(&category) { categories.push(category); }
            cause = source.source();
        }
        let said = categories.join(": ");
        let said = if !error.is_timeout() {
            said
        } else if error.is_connect() {
            format!("connection timed out - {dialed} did not take the connection within {} seconds. Say {asked} could not be reached and do not retry.", self.connect.as_secs())
        } else if self.turn_bound {
            format!("{said} - the turn's --timeout or timeout_sec ran out before the answer came")
        } else if self.timeout.is_zero() {
            format!("{said} - the peer stopped sending for {} seconds", self.read_idle.as_secs())
        } else {
            let more = match self.timeout < THE_LONGEST_WEB_TOTAL {
                true => format!(" The operator can allow up to {} seconds with `web.timeout_secs`.", THE_LONGEST_WEB_TOTAL.as_secs()),
                false => String::new(),
            };
            format!(
                "{said} - {asked} took too long: it did not finish within {} seconds, or sent nothing for {} seconds.{more} Say {asked} took too long and do not retry.",
                self.timeout.as_secs(),
                self.read_idle.as_secs()
            )
        };
        self.redactor.redact(&said).0
    }

    fn from_config(config: &Config) -> Settings {
        let str_at = |path: &str| {
            config
                .get(path)
                .and_then(|e| e.node.as_str())
                .map(str::to_owned)
                .filter(|s| !s.is_empty())
        };
        let int_at = |path: &str| config.get(path).and_then(|e| e.node.as_integer());

        let allowlist = crate::security::egress::from_config(config);

        Settings {
            redactor: crate::sandbox::redaction::from_config(Some(config)), provider: str_at("web.search.provider").unwrap_or_else(|| "none".into()),
            base_url: str_at("web.search.base_url"),
            api_key: str_at("web.search.api_key"),
            timeout: config.written_in_a_layer("web.timeout_secs").and_then(|entry| entry.node.as_integer()).map(|secs| Duration::from_secs(secs.max(1) as u64)).unwrap_or(WEB_TOTAL),
            turn_bound: false,
            read_idle: WEB_READ_IDLE,
            connect: WEB_CONNECT,
            max_content_bytes: int_at("web.max_content_bytes")
                .unwrap_or(5_242_880)
                .max(1024) as usize,
            user_agent: configured_user_agent(Some(config)),
            allowlist,
        }
    }
}

pub fn configured_user_agent(config: Option<&Config>) -> String {
    config
        .and_then(|config| config.get("web.user_agent"))
        .and_then(|e| e.node.as_str())
        .filter(|agent| !agent.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("resolute/{}", env!("CARGO_PKG_VERSION")))
}

fn host_allowed(settings: &Settings, host: &str, port: u16) -> Result<(), String> {
    if settings.allowlist.configuration_is_unreadable() {
        return Err(unreadable_configuration(host, port));
    }
    if settings.allowlist.permits_full_egress(host, port) {
        Ok(())
    } else {
        let reason = crate::security::egress::DENY_NOT_ALLOWLISTED;
        Err(format!(
            "web: {host}:{port} refused. {reason} (This tool's manifest allows full egress; \
             the refusal comes from [network] egress_allowlist). The manual explains the repair under \"When network access is refused\"."
        ))
    }
}

fn unreadable_configuration(host: &str, port: u16) -> String {
    format!(
        "web: {host}:{port} refused. Your config.toml could not be read, so whatever \
         `[network] egress_allowlist` says in it is not being applied and this tool \
         is not going to reach a host on the strength of a file nobody could parse. \
         The operator runs `resolute config check` to see what is wrong with it; say the fetch was refused and do not retry it. The manual explains the repair under \"When network access is refused\"."
    )
}

fn fetch_host_allowed(settings: &Settings, host: &str, port: u16) -> Result<(), String> {
    if settings.allowlist.configuration_is_unreadable() {
        return Err(unreadable_configuration(host, port));
    }
    if settings.allowlist.is_configured() {
        return match crate::security::egress::decide(Egress::Allowlist, &settings.allowlist, host, port) {
            Decision::Allow => Ok(()),
            Decision::Deny(reason) => Err(format!(
                "web: {host}:{port} refused. {reason} (This tool's manifest allows full egress; \
                 the refusal comes from [network] egress_allowlist). The manual explains the repair under \"When network access is refused\"."
            )),
        };
    }
    Ok(())
}

fn refused_configuration(egress: Option<&Allowlist>, args: &Map<String, Value>, why: String) -> String {
    if let Some(policy) = egress {
        let target = args.get("url").and_then(Value::as_str).and_then(|raw| reqwest::Url::parse(raw).ok()).and_then(|url| host_port(&url).ok());
        let (host, port) = target.unwrap_or_else(|| ("unavailable-configuration".into(), 0));
        if let Err(error) = policy.record_connection(&host, port, None, "refused_configuration") {
            return format!("{why} The refusal audit could not be written: {error}; its decision was sent to stderr.");
        }
    }
    why
}

fn refused_destination(settings: &Settings, host: &str, port: u16, decision: &str, why: String) -> String {
    match settings.allowlist.record_connection(host, port, None, decision) {
        Ok(()) => why,
        Err(error) => format!("{why} The connection audit could not be written: {error}; its refusal decision was sent to stderr. The operator repairs the daemon log before retrying."),
    }
}

fn checked_destination(settings: &Settings, url: &reqwest::Url) -> Result<(String, u16, Option<std::net::SocketAddr>), String> {
    let (host, port) = host_port(url)?;
    if let Err(why) = settings.allowlist.record_connection(&host, port, None, "requested") {
        return Err(refused_destination(settings, &host, port, "refused_unrecordable", format!("web: the connection audit could not be written: {why}. Nothing was dialed.")));
    }
    fetch_host_allowed(settings, &host, port).map_err(|why| refused_destination(settings, &host, port, "refused_policy", why))?;
    let literal = host.trim_start_matches('[').trim_end_matches(']').parse::<std::net::IpAddr>().ok();
    let pinned = match literal {
        Some(ip) if settings.allowlist.permits(&ip.to_string(), port) => Some(std::net::SocketAddr::new(ip, port)),
        _ => the_address_a_name_may_reach(&host, port, settings.timeout).map_err(|why| {
            let decision = if why.contains("looked up") || why.contains("no addresses") { "refused_unresolvable" } else { "refused_private" };
            refused_destination(settings, &host, port, decision, why)
        })?,
    };
    for decision in ["resolved", "connect"] {
        if let Err(why) = settings.allowlist.record_connection(&host, port, pinned, decision) {
            return Err(refused_destination(settings, &host, port, "refused_unrecordable", format!("web: the connection audit could not be written: {why}. Nothing was dialed.")));
        }
    }
    Ok((host, port, pinned))
}

fn the_configured_provider(settings: &Settings, host: &str, port: u16) -> bool {
    settings.base_url.as_deref().and_then(|base| reqwest::Url::parse(base).ok()).and_then(|base| host_port(&base).ok())
        .is_some_and(|(named, named_port)| named.eq_ignore_ascii_case(host) && named_port == port)
}

fn provider_destination(settings: &Settings, url: &reqwest::Url) -> Result<(String, u16, Vec<std::net::SocketAddr>), String> {
    let (host, port) = host_port(url)?;
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let written_as_this_machine = bare.eq_ignore_ascii_case("localhost");
    let literal = bare.parse::<std::net::IpAddr>().ok();
    if !the_configured_provider(settings, &host, port) || (literal.is_none() && !written_as_this_machine) {
        return checked_destination(settings, url).map(|(host, port, pinned)| (host, port, pinned.into_iter().collect()));
    }
    let pinned = match literal {
        Some(ip) => vec![std::net::SocketAddr::new(ip, port)],
        None => vec![
            std::net::SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), port),
            std::net::SocketAddr::new(std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST), port),
        ],
    };
    for address in &pinned {
        for decision in ["requested", "resolved", "connect"] {
            if let Err(why) = settings.allowlist.record_connection(&host, port, Some(*address), decision) {
                return Err(refused_destination(settings, &host, port, "refused_unrecordable", format!("web: the connection audit could not be written: {why}. Nothing was dialed.")));
            }
        }
    }
    Ok((host, port, pinned))
}

pub(crate) fn block_on<F: std::future::Future>(future: F) -> Result<F::Output, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("web: could not start the HTTP runtime: {e}"))?;
    runtime.block_on(async {
        tokio::pin!(future);
        loop {
            if crate::sandbox::kill::this_thread_is_told_to_stop() { return Err("The web call was canceled.".into()); }
            if let Ok(answer) = tokio::time::timeout(Duration::from_millis(100), &mut future).await { return Ok(answer); }
        }
    })
}

fn http_builder_after(settings: &Settings, spent: Duration) -> reqwest::ClientBuilder {
    let builder = crate::security::outbound::a_client_that_stays_where_it_was_sent().read_timeout(settings.read_idle).connect_timeout(settings.connect);
    if settings.timeout.is_zero() { builder } else { builder.timeout(settings.timeout.saturating_sub(spent).max(Duration::from_millis(1))) }
}

fn the_address_a_name_may_reach(host: &str, port: u16, within: Duration) -> Result<Option<std::net::SocketAddr>, String> {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = bare.parse::<std::net::IpAddr>() {
        return if reachable_from_a_name(ip) { Ok(Some(std::net::SocketAddr::new(ip, port))) }
            else { Err(format!("WebFetch: {host}:{port} refused: private network addresses are closed by default. If this is where it should go, the operator can add `{host}:{port}` to `[network] egress_allowlist`; say so and do not retry. WebSearch still reaches the search provider the operator configured. The manual explains the repair under \"When network access is refused\".")) };
    }
    if bare.eq_ignore_ascii_case("localhost") || bare.to_ascii_lowercase().ends_with(".localhost") {
        return Err(format!("WebFetch: {host}:{port} refused: loopback is closed by default. If this is where it should go, the operator can add `{host}:{port}` to `[network] egress_allowlist`; say so and do not retry. WebSearch still reaches the search provider the operator configured. The manual explains the repair under \"When network access is refused\"."));
    }
    let found = crate::security::local::resolve_addresses_within(bare, port, within).map_err(|why| {
        if why.kind() == std::io::ErrorKind::TimedOut {
            return format!("WebFetch: {host}:{port}: looking up the name took longer than the call may run, so nothing was fetched. Say the site did not answer in time and do not retry it in this turn.");
        }
        format!(
            "WebFetch: {host}:{port} refused. The name could not be looked up here ({why}), so \
             the address it would reach cannot be checked, and it is not handed to a second \
             lookup that might answer differently. Try again, or allowlist the address itself. The manual explains the repair under \"When network access is refused\"."
        )
    })?;
    let found: Vec<std::net::SocketAddr> = found;
    if let Some(inside) = found.iter().find(|address| !reachable_from_a_name(address.ip())) {
        let ip = inside.ip();
        return Err(format!(
            "WebFetch: {host}:{port} refused. The name resolves to {ip}, an address on this \
             machine or its private network, and an allowed name is not taken to stand for \
             whatever address it resolves to. If {ip} is where this should go, the operator can add \
             `{}:{port}` to `[network] egress_allowlist`; say so and do not retry. WebSearch still reaches the search provider the operator configured. The manual explains the repair under \"When network access is refused\".",
            match ip {
                std::net::IpAddr::V6(_) => format!("[{ip}]"),
                std::net::IpAddr::V4(_) => ip.to_string(),
            }
        ));
    }
    found.first().copied().map(Some).ok_or_else(|| format!("WebFetch: {host}:{port} refused: DNS returned no addresses to check."))
}

pub(crate) fn reachable_from_a_name(ip: std::net::IpAddr) -> bool {
    if crate::security::local::interface_addresses().map_or(true, |addresses| addresses.contains(&ip)) { return false; }
    match ip {
        std::net::IpAddr::V4(v4) => {
            let [first, second, ..] = v4.octets();
            !(v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || first == 0
                || first >= 224
                || v4.is_broadcast()
                || (first == 100 && (64..128).contains(&second))
                || (first == 198 && (18..20).contains(&second))
                || (first == 192 && second == 0 && v4.octets()[2] == 0)
                || v4.octets() == [168, 63, 129, 16])
        }
        std::net::IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => reachable_from_a_name(std::net::IpAddr::V4(v4)),
            None => {
                let segments = v6.segments();
                let first = segments[0];
                let embedded = |high: u16, low: u16| {
                    std::net::Ipv4Addr::new((high >> 8) as u8, high as u8, (low >> 8) as u8, low as u8)
                };
                if segments[..6] == [0; 6] || segments[..6] == [0, 0, 0, 0, 0xffff, 0] || segments[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                    return reachable_from_a_name(std::net::IpAddr::V4(embedded(segments[6], segments[7])));
                }
                if first == 0x2002 {
                    return reachable_from_a_name(std::net::IpAddr::V4(embedded(segments[1], segments[2])));
                }
                !(v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() || first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80 || first & 0xffc0 == 0xfec0 || segments[..3] == [0x64, 0xff9b, 1])
            }
        },
    }
}

fn host_port(url: &reqwest::Url) -> Result<(String, u16), String> {
    let host = url
        .host_str()
        .ok_or_else(|| format!("web: `{url}` has no host."))?
        .to_owned();
    let port = url
        .port_or_known_default()
        .ok_or_else(|| format!("web: `{url}` has no port and no default for its scheme."))?;
    Ok((host, port))
}

pub fn search(args: &Map<String, Value>, cwd: &Path) -> Result<Map<String, Value>, String> {
    search_under(args, cwd, None)
}

pub fn search_under(args: &Map<String, Value>, cwd: &Path, egress: Option<&Allowlist>) -> Result<Map<String, Value>, String> {
    let mut settings = Settings::load(cwd).map_err(|why| refused_configuration(egress, args, why))?;
    if let Some(egress) = egress { settings.allowlist = egress.clone(); }
    search_with(&settings, args, cwd)
}

pub const SEARCH_TURNED_OFF: &str = "Web search is turned off: the operator set `web.search.provider = \"off\"`, so nothing was searched and no query left this machine. Do not retry; say so, and the operator can choose a provider with `/web-config`.";

fn search_with(settings: &Settings, args: &Map<String, Value>, cwd: &Path) -> Result<Map<String, Value>, String> {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .ok_or("WebSearch: `query` is required.")?;
    let limit = args.get("limit").and_then(Value::as_i64).unwrap_or(10);

    let redactor = crate::sandbox::redaction::Redactor::new();
    if let Some(kind) = crate::security::injection::outbound_secret(&redactor, query) {
        return Err(crate::security::injection::refusal(&kind));
    }

    let results = match settings.provider.as_str() {
        "off" => {
            return Err(SEARCH_TURNED_OFF.to_string());
        }
        "none" | "" => {
            let (results, using) = search_auto::search(settings, cwd, query, limit)?;
            return Ok(json!({"results": results, "search": using}).as_object().unwrap().clone());
        }
        "brave" => brave(settings, query, limit)?,
        "searxng" => searxng(settings, query, limit)?,
        "tavily" => tavily(settings, query, limit)?,
        "exa" => exa(settings, query, limit)?,
        "parallel" => parallel(settings, query, limit)?,
        "firecrawl" => firecrawl(settings, query, limit)?,
        other => {
            return Err(format!(
                "WebSearch: `{other}` is not a search provider this build knows. \
                 Known: {}.",
                PROVIDERS
                    .iter()
                    .map(|p| p.id)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    };

    let mut out = Map::new();
    out.insert("search".into(), json!(format!("Configured search provider: {}", settings.provider)));
    out.insert("results".into(), Value::Array(results));
    Ok(out)
}

fn brave(settings: &Settings, query: &str, limit: i64) -> Result<Vec<Value>, String> {
    let key = settings.api_key.as_deref().ok_or(
        "WebSearch: provider `brave` needs `[web.search] api_key`. \
         The operator points it at a secrets entry (`api_key = \"secrets:web.api_key\"`) rather than \
         writing the key into config.toml; say that search is not configured and do not retry.",
    )?;
    let base = settings
        .base_url
        .clone()
        .unwrap_or_else(|| "https://api.search.brave.com/res/v1/web/search".into());
    let url =
        reqwest::Url::parse(&base).map_err(|e| format!("WebSearch: the configured endpoint is not a URL: {e}. The operator repairs web.search.base_url before retrying."))?;
    let (host, port) = host_port(&url)?;
    host_allowed(settings, &host, port)?;

    let client = search_auto::client(settings, &url)?;
    let body: Value = block_on(async {
        let response = client
            .get(url)
            .query(&[("q", query), ("count", &limit.to_string())])
            .header("X-Subscription-Token", key)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| format!("WebSearch: search provider unresponsive: {}", settings.search_unanswered(&e)))?;
        let status = response.status();
        if !status.is_success() {
            return Err(format!(
                "WebSearch: search provider returned HTTP {}.{}",
                status.as_u16(),
                if status.as_u16() == 401 || status.as_u16() == 403 {
                    " Check `[web.search] api_key`."
                } else {
                    ""
                }
            ));
        }
        crate::security::outbound::read_peer_json(response).await
            .map_err(|e| format!("WebSearch: search provider returned unreadable JSON: {e}"))
    })??;

    Ok(collect(
        body.get("web").and_then(|w| w.get("results")),
        "description",
        limit,
    ))
}

fn searxng(settings: &Settings, query: &str, limit: i64) -> Result<Vec<Value>, String> {
    let base = settings.base_url.as_deref().ok_or(
        "WebSearch: provider `searxng` needs `[web.search] base_url` - the address of \
         your SearXNG instance, e.g. \"http://localhost:8888\".",
    )?;
    let url = reqwest::Url::parse(base)
        .and_then(|u| u.join("search"))
        .map_err(|e| format!("WebSearch: the configured endpoint is not a URL: {e}. The operator repairs web.search.base_url before retrying."))?;
    let (host, port) = host_port(&url)?;
    host_allowed(settings, &host, port)?;

    let client = search_auto::client(settings, &url)?;
    let body: Value = block_on(async {
        let mut request = client
            .get(url)
            .query(&[("q", query), ("format", "json")])
            .header("Accept", "application/json");
        if let Some(key) = settings.api_key.as_deref() {
            request = request.bearer_auth(key);
        }
        let response = request
            .send()
            .await
            .map_err(|e| format!("WebSearch: search provider unresponsive: {}", settings.search_unanswered(&e)))?;
        let status = response.status();
        if !status.is_success() {
            return Err(format!(
                "WebSearch: search provider returned HTTP {}.",
                status.as_u16()
            ));
        }
        crate::security::outbound::read_peer_json(response).await
            .map_err(|e| format!("WebSearch: search provider returned unreadable JSON: {e}"))
    })??;

    Ok(collect(body.get("results"), "content", limit))
}

fn post_json(settings: &Settings, url: &str, auth: Auth<'_>, body: Value) -> Result<Value, String> {
    let url =
        reqwest::Url::parse(url).map_err(|e| format!("WebSearch: the configured endpoint is not a URL: {e}. The operator repairs web.search.base_url before retrying."))?;
    let (host, port) = host_port(&url)?;
    host_allowed(settings, &host, port)?;

    let client = search_auto::client(settings, &url)?;
    block_on(async {
        let request = client
            .post(url)
            .json(&body)
            .header("Accept", "application/json");
        let request = match auth {
            Auth::Bearer(key) => request.bearer_auth(key),
            Auth::Header(name, key) => request.header(name, key),
        };
        let response = request
            .send()
            .await
            .map_err(|e| format!("WebSearch: search provider unresponsive: {}", settings.search_unanswered(&e)))?;
        let status = response.status();
        if !status.is_success() {
            let hint = match status.as_u16() {
                401 | 403 => " Check the API key - run `/web-config` to re-enter it.",
                429 => " Rate limited or out of credit for this provider.",
                _ => "",
            };
            return Err(format!(
                "WebSearch: search provider returned HTTP {}.{hint}",
                status.as_u16()
            ));
        }
        crate::security::outbound::read_peer_json(response).await
            .map_err(|e| format!("WebSearch: search provider returned unreadable JSON: {e}"))
    })?
}

enum Auth<'a> {
    Bearer(&'a str),
    Header(&'static str, &'a str),
}

fn require_key<'a>(settings: &'a Settings, id: &str) -> Result<&'a str, String> {
    settings.api_key.as_deref().ok_or_else(|| {
        format!(
            "WebSearch: provider `{id}` needs an API key. The operator enters it with \
             `/web-config`, which writes it to this home's secrets file, never to \
             config.toml; say that search is not configured and do not retry."
        )
    })
}

fn tavily(settings: &Settings, query: &str, limit: i64) -> Result<Vec<Value>, String> {
    let key = require_key(settings, "tavily")?;
    let base = settings
        .base_url
        .as_deref()
        .unwrap_or("https://api.tavily.com/search");
    let body = json!({"query": query, "max_results": limit.clamp(1, 20)});
    let reply = post_json(settings, base, Auth::Bearer(key), body)?;
    Ok(collect(reply.get("results"), "content", limit))
}

fn exa(settings: &Settings, query: &str, limit: i64) -> Result<Vec<Value>, String> {
    let key = require_key(settings, "exa")?;
    let base = settings
        .base_url
        .as_deref()
        .unwrap_or("https://api.exa.ai/search");
    let body = json!({
        "query": query,
        "numResults": limit.clamp(1, 100),
        "contents": {"text": {"maxCharacters": SNIPPET_CHARS}},
    });
    let reply = post_json(settings, base, Auth::Header("x-api-key", key), body)?;
    Ok(collect_with(reply.get("results"), limit, |item| {
        item.get("highlights")
            .and_then(Value::as_array)
            .and_then(|h| h.first())
            .and_then(Value::as_str)
            .or_else(|| item.get("text").and_then(Value::as_str))
            .unwrap_or("")
            .to_string()
    }))
}

fn parallel(settings: &Settings, query: &str, limit: i64) -> Result<Vec<Value>, String> {
    let key = require_key(settings, "parallel")?;
    let base = settings
        .base_url
        .as_deref()
        .unwrap_or("https://api.parallel.ai/v1/search");
    let body = json!({
        "objective": query,
        "search_queries": [query],
        "max_chars_total": SNIPPET_CHARS * limit.clamp(1, 50),
    });
    let reply = post_json(settings, base, Auth::Header("x-api-key", key), body)?;
    Ok(collect_with(reply.get("results"), limit, |item| {
        let joined = item
            .get("excerpts")
            .and_then(Value::as_array)
            .map(|xs| {
                xs.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        truncate_chars(&joined, SNIPPET_CHARS as usize)
    }))
}

fn firecrawl(settings: &Settings, query: &str, limit: i64) -> Result<Vec<Value>, String> {
    let key = require_key(settings, "firecrawl")?;
    let base = settings
        .base_url
        .as_deref()
        .unwrap_or("https://api.firecrawl.dev/v2/search");
    let body = json!({"query": query, "limit": limit.clamp(1, 100)});
    let reply = post_json(settings, base, Auth::Bearer(key), body)?;
    Ok(collect(
        reply.get("data").and_then(|d| d.get("web")),
        "description",
        limit,
    ))
}

const SNIPPET_CHARS: i64 = 400;

fn truncate_chars(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((cut, _)) => format!("{}...", &text[..cut]),
        None => text.to_string(),
    }
}

fn collect(raw: Option<&Value>, snippet_key: &str, limit: i64) -> Vec<Value> {
    let Some(Value::Array(items)) = raw else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let url = item.get("url").and_then(Value::as_str)?;
            Some(json!({
                "title": item.get("title").and_then(Value::as_str).unwrap_or(""),
                "url": url,
                "snippet": item.get(snippet_key).and_then(Value::as_str).unwrap_or(""),
            }))
        })
        .take(limit.max(0) as usize)
        .collect()
}

fn collect_with(raw: Option<&Value>, limit: i64, snippet: impl Fn(&Value) -> String) -> Vec<Value> {
    let Some(Value::Array(items)) = raw else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let url = item.get("url").and_then(Value::as_str)?;
            Some(json!({
                "title": item.get("title").and_then(Value::as_str).unwrap_or(""),
                "url": url,
                "snippet": snippet(item),
            }))
        })
        .take(limit.max(0) as usize)
        .collect()
}

pub fn fetch(args: &Map<String, Value>, cwd: &Path) -> Result<Map<String, Value>, String> {
    fetch_under(args, cwd, None)
}

pub fn fetch_under(args: &Map<String, Value>, cwd: &Path, egress: Option<&Allowlist>) -> Result<Map<String, Value>, String> {
    let mut settings = Settings::load(cwd).map_err(|why| refused_configuration(egress, args, why))?;
    if let Some(egress) = egress { settings.allowlist = egress.clone(); }
    fetch_with(settings, args)
}

fn fetch_with(settings: Settings, args: &Map<String, Value>) -> Result<Map<String, Value>, String> {
    let raw_url = args
        .get("url")
        .and_then(Value::as_str)
        .ok_or("WebFetch: `url` is required.")?;
    let depth = args
        .get("extract_depth")
        .and_then(Value::as_str)
        .unwrap_or("markdown");

    let redactor = crate::sandbox::redaction::Redactor::new();
    if let Some(kind) = crate::security::injection::outbound_secret(&redactor, raw_url) {
        return Err(crate::security::injection::refusal(&kind));
    }

    let url = reqwest::Url::parse(raw_url)
        .map_err(|e| format!("WebFetch: `{raw_url}` is not a URL: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!(
            "WebFetch: scheme `{}` is not fetchable. Use http or https; \
             for local files use Read.",
            url.scheme()
        ));
    }
    let looked_up = std::time::Instant::now();
    let (host, _port, pinned) = checked_destination(&settings, &url)?;
    let spent = looked_up.elapsed();
    let fetched_from = url.clone();

    let client = match pinned {
        Some(address) => http_builder_after(&settings, spent)
            .user_agent(settings.user_agent.clone())
            .resolve(&host, address)
            .retry(reqwest::retry::never())
            .no_proxy()
            .build()
            .map_err(|e| format!("web: could not build the HTTP client: {}", settings.unanswered(&e)))?,
        None => http_builder_after(&settings, spent)
            .user_agent(settings.user_agent.clone())
            .build()
            .map_err(|e| format!("web: could not build the HTTP client: {}", settings.unanswered(&e)))?,
    };
    let max = settings.max_content_bytes;
    let unanswered = |e: reqwest::Error| settings.unanswered(&e);
    let header = |response: &reqwest::Response, name: reqwest::header::HeaderName| {
        response.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_owned)
    };
    let (status, content_type, bytes, truncated, location, encoding) = block_on(async {
        let response = client
            .get(url)
            .header("Accept", "text/html,application/xhtml+xml,text/plain,*/*")
            .header("Accept-Encoding", "identity")
            .send()
            .await
            .map_err(|e| format!("WebFetch: {}", unanswered(e)))?;
        let status = response.status();
        let content_type = header(&response, reqwest::header::CONTENT_TYPE).unwrap_or_default();
        let location = header(&response, reqwest::header::LOCATION);
        let encoding = header(&response, reqwest::header::CONTENT_ENCODING)
            .map(|said| said.trim().to_ascii_lowercase())
            .filter(|said| !said.is_empty() && said != "identity");

        use tokio_stream::StreamExt;
        let mut stream = response.bytes_stream();
        let mut buf: Vec<u8> = Vec::new();
        let mut truncated = false;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| format!("WebFetch: transfer failed: {}", unanswered(e)))?;
            let room = max.saturating_sub(buf.len());
            if chunk.len() > room {
                buf.extend_from_slice(&chunk[..room]);
                truncated = true;
                break;
            }
            buf.extend_from_slice(&chunk);
        }
        Ok::<_, String>((status, content_type, buf, truncated, location, encoding))
    })??;
    let location = location.map(|said| fetched_from.join(&said).map_or(said, |meant| meant.to_string()));

    let body = match (&encoding, not_text(&content_type, &bytes)) {
        (Some(encoding), _) => format!(
            "[The response body is encoded `{encoding}` (Content-Encoding), though WebFetch asked \
             for none, and WebFetch does not decode it, so it is not shown: as text it would be \
             noise read as the page. {} bytes, content type `{}`.]",
            bytes.len(),
            if content_type.is_empty() { "not given" } else { content_type.as_str() }
        ),
        (None, Some(kind)) => format!(
            "[The response body is {kind} ({} bytes{}, content type `{}`), not text, so it is not \
             shown. WebFetch returns pages as text; nothing here can read this body.]",
            bytes.len(),
            if truncated { ", cut at the size limit" } else { "" },
            if content_type.is_empty() { "not given" } else { content_type.as_str() }
        ),
        (None, None) => decoded(&content_type, &bytes),
    };
    let title = html_title(&body).unwrap_or_default();
    let content = match depth {
        "raw" => body,
        "text" => html_to_text(&body, &content_type),
        _ => html_to_markdown(&body, &content_type),
    };

    let content = if status.is_success() {
        content
    } else if status.is_redirection() {
        format!(
            "[HTTP {} {}]\n\nThe page answered with a redirect to {}. WebFetch does not follow \
             redirects: fetch that address if it is the page you want; its host and port must \
             be in `[network] egress_allowlist` for the fetch to go there.\n\n{content}",
            status.as_u16(),
            status.canonical_reason().unwrap_or(""),
            location.as_deref().unwrap_or("no address (the answer carried no Location)")
        )
    } else {
        format!(
            "[HTTP {} {}]\n\n{content}",
            status.as_u16(),
            status.canonical_reason().unwrap_or("")
        )
    };

    let mut out = Map::new();
    out.insert("content".into(), Value::String(content.clone()));
    out.insert("title".into(), Value::String(title));
    out.insert("content_type".into(), Value::String(content_type));
    out.insert("size".into(), Value::from(content.len()));
    out.insert("truncated".into(), Value::Bool(truncated));
    if let Some(location) = location.filter(|_| status.is_redirection()) {
        out.insert("redirect_to".into(), Value::String(location));
    }
    if let Some(encoding) = encoding {
        out.insert("content_encoding".into(), Value::String(encoding));
    }
    if truncated {
        out.insert(
            "truncated_note".into(),
            Value::String(format!(
                "The page is longer than the {} bytes `web.max_content_bytes` lets WebFetch keep; only \
                 its first {} bytes were read, and WebFetch has no way to ask for the rest.",
                bytes.len(),
                bytes.len()
            )),
        );
    }
    Ok(out)
}

fn decoded(content_type: &str, bytes: &[u8]) -> String {
    let says_utf8 = content_type.to_ascii_lowercase().replace(['"', ' '], "").contains("charset=utf-8");
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(err) if err.error_len().is_some() && !says_utf8 => bytes.iter().map(|byte| char::from(*byte)).collect(),
        Err(_) => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn not_text(content_type: &str, bytes: &[u8]) -> Option<&'static str> {
    let kind = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let textual = kind.starts_with("text/")
        || kind.ends_with("+json")
        || kind.ends_with("+xml")
        || ["application/json", "application/xml", "application/javascript", "application/x-javascript", "application/ecmascript"]
            .contains(&kind.as_str());
    if textual {
        return None;
    }
    if kind == "application/pdf" || bytes.starts_with(b"%PDF-") {
        return Some("a PDF document");
    }
    if kind.starts_with("image/") {
        return Some("an image");
    }
    if kind.starts_with("audio/") || kind.starts_with("video/") {
        return Some("audio or video");
    }
    let sample = &bytes[..bytes.len().min(8192)];
    let controls = sample
        .iter()
        .filter(|byte| (**byte < 0x20 && !matches!(**byte, b'\t' | b'\n' | b'\r' | 0x0c | 0x1b)) || **byte == 0x7f)
        .count();
    let undecodable = sample.contains(&0) || controls * 10 > sample.len();
    undecodable.then_some("binary data")
}

fn is_html(content_type: &str, body: &str) -> bool {
    if content_type.to_ascii_lowercase().contains("html") {
        return true;
    }
    if !content_type.is_empty() {
        return false;
    }
    let head = body.trim_start().to_ascii_lowercase();
    head.starts_with("<!doctype html") || head.starts_with("<html")
}

pub(crate) const MOST_HTML_NESTING: usize = 256;

fn deepest_nesting(tree: &std::rc::Rc<htmd::Node>) -> usize {
    let mut deepest = 0;
    let mut waiting = vec![(tree.clone(), 0)];
    while let Some((node, depth)) = waiting.pop() {
        deepest = deepest.max(depth);
        if depth > MOST_HTML_NESTING {
            break;
        }
        waiting.extend(node.children.borrow().iter().map(|child| (child.clone(), depth + 1)));
    }
    deepest
}

pub(crate) const MOST_MERGED_SIBLINGS: usize = 1000;

const KEPT_APART_AS_BLOCKS: &[&str] = &[
    "address", "article", "aside", "base", "basefont", "blockquote", "body", "caption", "center", "col", "colgroup", "dd",
    "details", "dialog", "dir", "div", "dl", "dt", "fieldset", "figcaption", "figure", "footer", "form", "frame", "frameset",
    "h1", "h2", "h3", "h4", "h5", "h6", "head", "header", "hr", "html", "iframe", "legend", "li", "link", "main", "menu",
    "menuitem", "nav", "noframes", "ol", "optgroup", "option", "p", "param", "pre", "script", "search", "section", "style",
    "summary", "table", "tbody", "td", "textarea", "tfoot", "th", "thead", "title", "tr", "track", "ul",
];

fn merged_by_the_converter(one: &htmd::Node, next: &htmd::Node) -> bool {
    use markup5ever_rcdom::NodeData;
    let (
        NodeData::Element { name: first, attrs: first_attrs, template_contents: first_template, mathml_annotation_xml_integration_point: first_point },
        NodeData::Element { name: second, attrs: second_attrs, template_contents: second_template, mathml_annotation_xml_integration_point: second_point },
    ) = (&one.data, &next.data)
    else {
        return false;
    };
    let only_text = |node: &htmd::Node| {
        let held = node.children.borrow();
        held.len() == 1 && matches!(held[0].data, NodeData::Text { .. })
    };
    let (named, next_named) = (first.local.as_ref(), second.local.as_ref());
    !KEPT_APART_AS_BLOCKS.contains(&named)
        && named != "a"
        && only_text(one)
        && only_text(next)
        && (first == second || matches!((named, next_named), ("i", "em") | ("em", "i") | ("b", "strong") | ("strong", "b")))
        && first_template.borrow().is_none()
        && second_template.borrow().is_none()
        && first_attrs == second_attrs
        && first_point == second_point
}

fn most_merges_under_one_parent(tree: &std::rc::Rc<htmd::Node>) -> usize {
    let mut most = 0;
    let mut waiting = vec![tree.clone()];
    while let Some(node) = waiting.pop() {
        let children = node.children.borrow();
        let merges = children.windows(2).filter(|pair| merged_by_the_converter(&pair[0], &pair[1])).count();
        most = most.max(merges);
        waiting.extend(children.iter().cloned());
    }
    most
}

fn too_many_merged_siblings() -> String {
    format!(
        "[The page has more than {MOST_MERGED_SIBLINGS} repeated inline elements side by side under one element, so \
         WebFetch did not convert it: merging that many could stall the process. Fetch it again with `extract_depth` \
         \"raw\" to read the HTML as it was sent.]"
    )
}

fn too_deeply_nested() -> String {
    format!(
        "[The page nests its HTML more than {MOST_HTML_NESTING} elements deep, so WebFetch did not \
         convert it: converting a page that deep could end the process. Fetch it again with \
         `extract_depth` \"raw\" to read the HTML as it was sent.]"
    )
}

const HTML_PARSED_BETWEEN_CHECKS: usize = 64 * 1024;

fn tree_within_the_nesting_limit(body: &str) -> Result<std::rc::Rc<htmd::Node>, String> {
    use html5ever::tendril::TendrilSink;
    let options = html5ever::ParseOpts {
        tree_builder: html5ever::tree_builder::TreeBuilderOpts { scripting_enabled: true, ..Default::default() },
        ..Default::default()
    };
    let mut parser = html5ever::parse_document(markup5ever_rcdom::RcDom::default(), options);
    let mut from = 0;
    while from < body.len() {
        let mut to = (from + HTML_PARSED_BETWEEN_CHECKS).min(body.len());
        while !body.is_char_boundary(to) {
            to += 1;
        }
        parser.process(body[from..to].into());
        from = to;
        if deepest_nesting(&parser.tokenizer.sink.sink.document) > MOST_HTML_NESTING {
            return Err(too_deeply_nested());
        }
    }
    let tree = parser.finish().document;
    if deepest_nesting(&tree) > MOST_HTML_NESTING {
        return Err(too_deeply_nested());
    }
    match most_merges_under_one_parent(&tree) > MOST_MERGED_SIBLINGS {
        true => Err(too_many_merged_siblings()),
        false => Ok(tree),
    }
}

fn converted(body: &str) -> Result<String, String> {
    tree_within_the_nesting_limit(body).map(|tree| htmd::HtmlToMarkdown::new().tree_to_markdown(&tree))
}

fn html_to_markdown(body: &str, content_type: &str) -> String {
    if !is_html(content_type, body) {
        return body.to_owned();
    }
    converted(body).unwrap_or_else(|unconverted| unconverted)
}

fn html_to_text(body: &str, content_type: &str) -> String {
    if !is_html(content_type, body) {
        return body.to_owned();
    }
    let markdown = match converted(body) {
        Ok(markdown) => markdown,
        Err(unconverted) => return unconverted,
    };
    let mut out = String::with_capacity(markdown.len());
    for line in markdown.lines() {
        let line = line.trim_start();
        let line = line.trim_start_matches(['#', '>', '-', '*', ' ']);
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn html_title(body: &str) -> Option<String> {
    let lower = body.to_ascii_lowercase();
    let open = lower.find("<title")?;
    let start = lower[open..].find('>')? + open + 1;
    let end = lower[start..].find("</title>")? + start;
    let title = body[start..end].trim();
    if title.is_empty() {
        None
    } else {
        Some(decode_entities(title))
    }
}

fn decode_entities(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

#[cfg(test)]
mod tests {
    #[test]
    fn public_addresses_on_this_machine_are_not_public_destinations() {
        crate::security::local::with_interfaces(vec!["203.0.113.9".parse().unwrap(), "2001:db8::9".parse().unwrap()], || {
            assert!(super::reachable_from_a_name("8.8.8.8".parse().unwrap()));
            for ip in ["203.0.113.9", "2001:db8::9"] { assert!(!super::reachable_from_a_name(ip.parse().unwrap()), "{ip}"); }
        });
        let actual = crate::security::local::interface_addresses().unwrap();
        assert!(actual.iter().any(|ip| ip.is_loopback()));
    }

    #[test]
    fn configuration_refusal_is_recorded_before_settings_exist() {
        let root = crate::storage::scratch::root().join(format!("config-refusal-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(root.join(".resolute")).unwrap();
        std::fs::write(root.join(".resolute/config.toml"), "max_turns = \"not a number\"\n").unwrap();
        let log = root.join("daemon.log");
        let policy = Allowlist::nothing().with_connection_audit(&log, "session", "config-failed");
        let args = serde_json::json!({"url":"https://8.8.8.8/"});
        assert!(super::fetch_under(args.as_object().unwrap(), &root, Some(&policy)).is_err());
        assert!(std::fs::read_to_string(&log).unwrap().contains("refused_configuration"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_private_fetch_records_its_refusal_without_connecting() {
        let root = crate::storage::scratch::root().join(format!("fetch-refusal-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let log = root.join("daemon.log");
        let mut configured = settings("");
        configured.allowlist = configured.allowlist.with_connection_audit(&log, "session", "fetch");
        let args = serde_json::json!({"url":"http://169.254.169.254/"});
        assert!(super::fetch_with(configured, args.as_object().unwrap()).is_err());
        let records = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(records.contains("refused_private"), "{records}");
        let mut unresolved = settings("");
        unresolved.allowlist = unresolved.allowlist.with_connection_audit(&log, "session", "unresolvable");
        crate::security::local::with_resolution(Err(std::io::ErrorKind::NotFound), || {
            let args = serde_json::json!({"url":"https://missing-name.test/"});
            assert!(super::fetch_with(unresolved, args.as_object().unwrap()).is_err());
        });
        assert!(std::fs::read_to_string(&log).unwrap().contains("refused_unresolvable"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn platform_and_site_local_addresses_are_closed() {
        assert!(super::reachable_from_a_name("8.8.8.8".parse().unwrap()));
        for ip in ["192.0.0.192", "192.0.0.1", "168.63.129.16", "fec0::1", "feff::1"] {
            assert!(!super::reachable_from_a_name(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn fetch_never_connects_when_its_connection_record_cannot_be_written() {
        let root = crate::storage::scratch::root().join(format!("fetch-route-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let mut s = settings("");
        s.timeout = Duration::from_secs(1);
        s.allowlist = Allowlist::parse(&[address.to_string()]).unwrap().with_connection_audit(&root, "session", "fetch");
        let args = serde_json::json!({"url":format!("http://{address}/")});
        let why = fetch_with(s, args.as_object().unwrap()).unwrap_err();
        assert!(why.contains("connection audit"), "{why}");
        assert!(listener.accept().is_err(), "an unrecorded fetch connected");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn fresh_fetch_permits_public_hosts_and_refuses_private_literals_before_connecting() {
        let fresh = settings("");
        assert!(fetch_host_allowed(&fresh, "example.com", 443).is_ok());
        for host in ["127.0.0.1", "10.1.2.3", "169.254.169.254", "100.64.0.1", "[::1]", "[fd00:ec2::254]", "[fe80::1]", "[::169.254.169.254]", "[::ffff:0:169.254.169.254]", "localhost"] {
            assert!(super::the_address_a_name_may_reach(host, 443, Duration::ZERO).is_err(), "{host}");
        }
    }

    #[test]
    fn a_name_is_held_to_the_public_addresses_however_the_private_one_is_written() {
        for inside in ["0.1.2.3", "198.18.0.1", "198.19.255.254", "64:ff9b::7f00:1", "64:ff9b::a00:1", "2002:c0a8:101::1", "2002:7f00:1::"] {
            let ip: std::net::IpAddr = inside.parse().unwrap();
            assert!(!super::reachable_from_a_name(ip), "{inside} was taken as a public address");
        }
        for outside in ["8.8.8.8", "2606:4700::1111", "64:ff9b::808:808", "2002:808:808::1"] {
            let ip: std::net::IpAddr = outside.parse().unwrap();
            assert!(super::reachable_from_a_name(ip), "the control failed: {outside} was refused");
        }
    }

    #[test]
    fn a_name_that_cannot_be_looked_up_is_refused_rather_than_left_to_another_lookup() {
        let said = super::the_address_a_name_may_reach("no-such-host.invalid", 443, Duration::ZERO)
            .expect_err("a name this lookup could not answer was passed on to a client that looks it up again");
        assert!(said.contains("could not be looked up"), "{said}");
    }

    #[test]
    fn a_body_that_is_not_text_is_named_and_not_decoded_into_replacement_characters() {
        assert_eq!(super::not_text("application/pdf", b"%PDF-1.7 ..."), Some("a PDF document"));
        assert_eq!(super::not_text("", b"%PDF-1.4\x00\xff"), Some("a PDF document"));
        assert_eq!(super::not_text("image/png", b"\x89PNG"), Some("an image"));
        assert_eq!(super::not_text("application/octet-stream", &[0x50, 0x4b, 0x03, 0x04, 0x00, 0xff]), Some("binary data"));
        assert_eq!(super::not_text("", b"Caf\xe9 cr\xe8me br\xfbl\xe9e, served na\xefvely.\n"), None, "a Latin-1 page with no content type was taken for binary data");
        assert_eq!(super::not_text("application/octet-stream", &[0x89, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x41]), Some("binary data"), "the control failed: control bytes without a NUL read as text");
        assert_eq!(super::not_text("text/html; charset=utf-8", b"<html>caf\xe9</html>"), None, "the control: a text page is text");
        assert_eq!(super::not_text("application/json", b"{}"), None);
        assert_eq!(super::not_text("", "plain words".as_bytes()), None);
    }

    #[test]
    fn a_page_that_is_not_utf8_and_does_not_say_so_is_read_as_latin_1() {
        assert_eq!(super::decoded("", b"Caf\xe9 cr\xe8me"), "Caf\u{e9} cr\u{e8}me");
        assert_eq!(super::decoded("text/html; charset=utf-8", "Caf\u{e9}".as_bytes()), "Caf\u{e9}", "the control failed: UTF-8 was not read as UTF-8");
        assert_eq!(super::decoded("text/plain; charset=UTF-8", b"Caf\xe9"), "Caf\u{fffd}", "a page that says it is UTF-8 was re-read as Latin-1");
    }

    use super::*;

    #[test]
    fn a_new_list_caps_search_and_fetch_to_the_same_destinations() {
        let mut current = settings("[network]\negress_allowlist = ['search.example.test:443']\n");
        current.allowlist = crate::security::egress::from_config(crate::config::built_in()).intersect_destinations(&current.allowlist);
        assert!(host_allowed(&current, "search.example.test", 443).is_ok());
        assert!(host_allowed(&current, "other.example.test", 443).is_err());
        assert!(fetch_host_allowed(&current, "search.example.test", 443).is_ok(), "the operator-listed host was refused after narrowing open internet");
    }

    fn settings(toml: &str) -> Settings {
        Settings::from_config(&crate::config::from_str_for_test(toml))
    }

    #[test]
    fn provider_defaults_to_automatic_search() {
        let settings = settings("");
        assert_eq!(settings.provider, "none");
        assert!(crate::tools::surface::this_installation_can_run("WebSearch", None));
    }

    #[test]
    fn search_turned_off_searches_nothing_and_says_so() {
        let root = crate::storage::scratch::root().join(format!("search-off-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let log = root.join("daemon.log");
        let mut off = settings("[web.search]\nprovider = \"off\"\n");
        assert_eq!(off.provider, "off");
        off.allowlist = off.allowlist.with_connection_audit(&log, "session", "search-off");
        let args = serde_json::json!({"query": "anything at all"});
        let refused = super::search_with(&off, args.as_object().unwrap(), &root).unwrap_err();
        assert!(refused.contains("Web search is turned off"), "{refused}");
        assert!(!refused.contains("not a search provider"), "{refused}");
        assert!(std::fs::read_to_string(&log).unwrap_or_default().is_empty(), "a search turned off still recorded a connection");
        let mut unknown = settings("");
        unknown.provider = "nowhere".into();
        let control = super::search_with(&unknown, args.as_object().unwrap(), &root).unwrap_err();
        assert!(control.contains("not a search provider"), "{control}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn brave_without_a_key_names_the_key() {
        let s = settings("[web.search]\nprovider = \"brave\"\n");
        let err = brave(&s, "q", 10).unwrap_err();
        assert!(err.contains("api_key"), "{err}");
    }

    #[test]
    fn searxng_without_a_base_url_names_the_key() {
        let s = settings("[web.search]\nprovider = \"searxng\"\n");
        let err = searxng(&s, "q", 10).unwrap_err();
        assert!(err.contains("base_url"), "{err}");
    }

    #[test]
    fn defaults_match_the_schema() {
        let s = settings("");
        assert_eq!(s.provider, "none");
        assert_eq!(s.timeout, WEB_TOTAL);
        assert_eq!(s.max_content_bytes, 5_242_880);
        assert!(s.user_agent.starts_with("resolute/"));
        assert!(s.allowlist.rules.is_empty());
    }

    fn with_an_unreadable_configuration(mut s: Settings) -> Settings {
        s.allowlist = crate::security::egress::Allowlist::from_unreadable_configuration();
        s
    }

    #[test]
    fn a_configuration_nobody_could_read_does_not_read_as_no_allowlist() {
        let configured = settings("[network]\negress_allowlist = [\"api.search.brave.com:443\"]\n");
        assert!(
            host_allowed(&configured, "api.search.brave.com", 443).is_ok(),
            "the control failed: a named host is refused even when the list names it"
        );
        assert!(
            host_allowed(&configured, "example.com", 443).is_err(),
            "the control failed: an unnamed host is permitted by a configured list"
        );

        let unreadable = with_an_unreadable_configuration(settings(
            "[network]\negress_allowlist = [\"api.search.brave.com:443\"]\n",
        ));
        assert!(
            !unreadable.allowlist.is_configured(),
            "an unreadable configuration reads as a configured one"
        );
        let refused = host_allowed(&unreadable, "api.search.brave.com", 443)
            .expect_err(
                "a configuration nobody could read widened egress to every host, so an \
                 operator who wrote an allowlist and then broke their config.toml \
                 silently lost it"
            );
        assert!(refused.contains("could not be read"), "{refused}");
        assert!(refused.contains("config check"), "{refused}");

        let fetch_refused = fetch_host_allowed(&unreadable, "api.search.brave.com", 443)
            .expect_err("an agent-chosen fetch was permitted on an unreadable configuration");
        assert!(fetch_refused.contains("could not be read"), "{fetch_refused}");
    }

    #[test]
    fn an_empty_allowlist_leaves_full_egress_alone() {
        let s = settings("");
        assert!(host_allowed(&s, "api.search.brave.com", 443).is_ok());
    }

    #[test]
    fn a_configured_allowlist_narrows_these_tools_too() {
        let s = settings("[network]\negress_allowlist = [\"api.search.brave.com:443\"]\n");
        assert!(host_allowed(&s, "api.search.brave.com", 443).is_ok());
        let denied = host_allowed(&s, "example.com", 443).unwrap_err();
        assert!(denied.contains("egress_allowlist"), "{denied}");
    }

    #[test]
    fn an_allowlist_entry_that_cannot_be_read_leaves_the_rest_of_the_list_in_force() {
        let s = settings(
            "[network]\negress_allowlist = [\"api.search.brave.com:443\", \"typo-no-port\"]\n",
        );
        assert!(
            host_allowed(&s, "api.search.brave.com", 443).is_ok(),
            "an entry the allowlist parser could not read took a readable one down with it"
        );
        let denied = host_allowed(&s, "example.com", 443).unwrap_err();
        assert!(
            denied.contains("egress_allowlist"),
            "one unreadable entry opened every host: {denied}"
        );
    }

    #[test]
    fn an_allowlist_whose_every_entry_is_unreadable_permits_nothing() {
        let s = settings("[network]\negress_allowlist = [\"typo-no-port\"]\n");
        assert!(s.allowlist.rules.is_empty());
        assert!(
            s.allowlist.is_configured(),
            "an operator who wrote the key reads as one who did not"
        );
        let denied = host_allowed(&s, "api.search.brave.com", 443).unwrap_err();
        assert!(
            denied.contains("egress_allowlist"),
            "an operator asked for a restriction, nothing in it could be read, \
             and the host was reached anyway: {denied}"
        );
    }

    #[test]
    fn webfetch_reaches_an_agent_chosen_public_host_when_no_allowlist_is_configured() {
        let s = settings("");
        assert!(!s.allowlist.is_configured());
        assert!(fetch_host_allowed(&s, "example.com", 443).is_ok());
    }

    #[test]
    fn webfetch_honors_a_configured_allowlist_and_permits_a_named_host() {
        let s = settings("[network]\negress_allowlist = [\"good.example.com:443\"]\n");
        assert!(
            fetch_host_allowed(&s, "good.example.com", 443).is_ok(),
            "a host the operator named was refused"
        );
        assert!(
            fetch_host_allowed(&s, "evil.example.com", 443).is_err(),
            "a host the operator did not name was reached"
        );
    }

    #[test]
    fn control_an_operator_who_configured_no_allowlist_keeps_full_egress() {
        let s = settings("");
        assert!(!s.allowlist.is_configured());
        assert!(host_allowed(&s, "api.search.brave.com", 443).is_ok());
    }

    #[test]
    fn results_are_normalized_and_capped() {
        let body = json!({"web": {"results": [
            {"title": "A", "url": "https://a.example", "description": "first"},
            {"title": "B", "url": "https://b.example", "description": "second"},
            {"title": "no url", "description": "dropped"},
        ]}});
        let out = collect(
            body.get("web").and_then(|w| w.get("results")),
            "description",
            1,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["title"], "A");
        assert_eq!(out[0]["snippet"], "first");
    }

    #[test]
    fn searxng_snippets_come_from_content() {
        let body =
            json!({"results": [{"title": "T", "url": "https://x.example", "content": "snip"}]});
        let out = collect(body.get("results"), "content", 10);
        assert_eq!(out[0]["snippet"], "snip");
    }

    #[test]
    fn title_is_extracted_and_unescaped() {
        let html = "<html><head><title>One &amp; Other</title></head><body>hi</body></html>";
        assert_eq!(html_title(html).as_deref(), Some("One & Other"));
        assert_eq!(html_title("<html><body>none</body></html>"), None);
    }

    #[test]
    fn markdown_extraction_keeps_structure_and_text_drops_it() {
        let html = "<html><body><h1>Heading</h1><p>Body text</p></body></html>";
        let md = html_to_markdown(html, "text/html");
        assert!(md.contains("# Heading"), "{md}");
        let text = html_to_text(html, "text/html");
        assert!(text.contains("Heading") && !text.contains('#'), "{text}");
    }

    #[test]
    fn non_html_bodies_are_left_alone() {
        let json_body = "{\"a\": 1}";
        assert_eq!(html_to_markdown(json_body, "application/json"), json_body);
        assert_eq!(html_to_text(json_body, "application/json"), json_body);
    }

    #[test]
    fn a_page_nested_past_the_limit_is_refused_on_an_ordinary_thread() {
        let converted_on_a_thread = |page: String| {
            let (sender, receiver) = std::sync::mpsc::channel();
            std::thread::Builder::new().stack_size(2 * 1024 * 1024).spawn(move || {
                let started = crate::enforcement::processor_time();
                let _ = sender.send((html_to_markdown(&page, "text/html"), html_to_text(&page, "text/html"), crate::enforcement::processor_time().saturating_sub(started)));
            }).unwrap();
            receiver.recv_timeout(std::time::Duration::from_secs(60)).expect("the conversion ended its thread or was still running after 60s")
        };
        let nested = |levels: usize| format!("<html><body>{}deep text{}</body></html>", "<div>".repeat(levels), "</div>".repeat(levels));
        let (markdown, text, took) = converted_on_a_thread(nested(MOST_HTML_NESTING - 3));
        assert!(markdown.contains("deep text") && text.contains("deep text"), "the control failed: a page nested to the limit did not convert on an ordinary thread: {markdown:?}");
        eprintln!("a page nested {} deep converted twice in {took:?}", MOST_HTML_NESTING - 3);
        for (shape, page) in [("divs", nested(200_000)), ("divs moved out of a table", format!("<html><body><table>{}deep text</table></body></html>", "<div>".repeat(200_000)))] {
            let (markdown, text, took) = converted_on_a_thread(page);
            eprintln!("a page of {shape} nested 200000 deep answered twice in {took:?}");
            for answer in [&markdown, &text] {
                assert!(answer.contains(&format!("more than {MOST_HTML_NESTING} elements deep")) && answer.contains("\"raw\"") && !answer.contains("deep text"), "{shape}: {answer:.300}");
            }
            assert!(took < std::time::Duration::from_secs(10), "refusing {shape} took {took:?}");
        }
    }

    #[test]
    fn a_page_of_more_merged_siblings_than_the_limit_is_refused_in_bounded_time() {
        let converted_on_a_thread = |page: String| {
            let (sender, receiver) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let started = crate::enforcement::processor_time();
                let _ = sender.send((html_to_markdown(&page, "text/html"), html_to_text(&page, "text/html"), crate::enforcement::processor_time().saturating_sub(started)));
            });
            receiver.recv_timeout(std::time::Duration::from_secs(60)).expect("the conversion was still running after 60s")
        };
        let paragraph = |count: usize| format!("<html><body><p>{}</p></body></html>", "<b>x</b>".repeat(count));
        let (markdown, _, took) = converted_on_a_thread(paragraph(100));
        eprintln!("100 bold siblings converted twice in {took:?}: {markdown}");
        assert!(markdown.contains(&"x".repeat(100)), "the control failed: 100 bold siblings did not merge into one bold run");
        let (markdown, _, took) = converted_on_a_thread(format!("<html><body><p>{}</p></body></html>", "<br>x".repeat(MOST_MERGED_SIBLINGS * 4)));
        assert!(markdown.contains('x') && !markdown.contains("repeated inline elements"), "the control failed: a long flat run that does not merge was refused: {markdown:.200}");
        eprintln!("4000 line breaks converted twice in {took:?}");
        for (shape, page) in [
            ("163840 short runs of two bold siblings", format!("<html><body><p>{}</p></body></html>", "<b>x</b><b>x</b><i>y</i>".repeat(163_840))),
            ("655360 bold siblings", paragraph(655_360)),
        ] {
            let (markdown, text, took) = converted_on_a_thread(page.clone());
            eprintln!("{shape} in {} bytes answered twice in {took:?}", page.len());
            for answer in [&markdown, &text] {
                assert!(answer.contains(&format!("more than {MOST_MERGED_SIBLINGS} repeated inline elements")) && answer.contains("\"raw\""), "{shape}: {answer:.300}");
            }
            assert!(took < std::time::Duration::from_secs(20), "refusing {shape} took {took:?}");
        }
    }

    #[test]
    fn a_file_url_is_refused_rather_than_read() {
        let args = json!({"url": "file:///etc/passwd"});
        let err = fetch(args.as_object().unwrap(), Path::new("/nonexistent")).unwrap_err();
        assert!(err.contains("not fetchable"), "{err}");
    }
}

#[cfg(test)]
mod peer_input_bounds {
    use super::*;
    fn check(route: &str) {
        for large in [false, true] {
            let padding = if large { "x".repeat(17 * 1024 * 1024) } else { "control".into() };
            let body = format!("{{\"results\":[],\"web\":{{\"results\":[]}},\"padding\":\"{padding}\"}}");
            let (url, peer) = crate::security::outbound::peer_reply_for_bound("application/json", body);
            let parsed = reqwest::Url::parse(&url).unwrap();
            let settings = Settings {
                redactor: Default::default(), provider: route.into(), base_url: Some(url.clone()), api_key: Some("fixture-search".into()),
                timeout: Duration::from_secs(10), turn_bound: false, max_content_bytes: 5 * 1024 * 1024,
                user_agent: "resolute-fixture".into(),
                allowlist: Allowlist::parse(&[format!("127.0.0.1:{}", parsed.port().unwrap())]).unwrap(),
                read_idle: Duration::from_secs(10),
            connect: WEB_CONNECT,
            };
            let answer = match route {
                "brave" => brave(&settings, "control", 1).map(|_|()),
                "searxng" => searxng(&settings, "control", 1).map(|_|()),
                _ => post_json(&settings, &url, Auth::Bearer("fixture-search"), json!({"query":"control"})).map(|_|()),
            };
            let sent = peer.join().unwrap();
            eprintln!("peer search: route={route} large={large} bytes_sent={sent} accepted={}", answer.is_ok());
            if large { assert!(answer.as_ref().err().is_some_and(|why|why.contains("byte limit")), "oversized search reply was accepted"); }
            else { assert!(answer.is_ok(), "small search control failed: {answer:?}"); }
        }
    }
    #[test]
    fn a_peer_brave_reply_is_refused_before_it_exceeds_the_byte_limit() { check("brave"); }
    #[test]
    fn a_peer_searxng_reply_is_refused_before_it_exceeds_the_byte_limit() { check("searxng"); }
    #[test]
    fn a_peer_post_search_reply_is_refused_before_it_exceeds_the_byte_limit() { check("post"); }
}

#[cfg(test)]
mod a_peer_that_stops_sending {
    use super::*;

    #[test]
    fn a_fetch_whose_reply_stalls_mid_body_ends_within_the_idle_bound() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let peer = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut seen = [0u8; 4096];
            let _ = std::io::Read::read(&mut stream, &mut seen);
            let _ = std::io::Write::write_all(&mut stream, b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 100000\r\n\r\nthe first part of a page");
            std::thread::sleep(Duration::from_secs(8));
        });
        let settings = Settings {
            redactor: Default::default(), provider: "none".into(), base_url: None, api_key: None,
            timeout: Duration::ZERO, turn_bound: false, max_content_bytes: 5 * 1024 * 1024,
            user_agent: "resolute-fixture".into(),
            allowlist: Allowlist::parse(&[format!("127.0.0.1:{port}")]).unwrap(),
            read_idle: Duration::from_secs(1),
            connect: WEB_CONNECT,
        };
        let args = json!({"url": format!("http://127.0.0.1:{port}/page")});
        let (sent, got) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sent.send(fetch_with(settings, args.as_object().unwrap()).map(|_| ()));
        });
        let answer = got.recv_timeout(Duration::from_secs(5));
        let _ = peer.join();
        let answer = answer.expect("a page that stopped sending mid-reply held WebFetch past its idle bound, with no timeout configured");
        let why = answer.expect_err("a page cut off mid-body was accepted as whole");
        assert!(why.contains("stopped sending"), "the fetch did not say the page stopped sending: {why}");
    }

    fn a_page_that_trickles_a_byte_at_a_time(gap: Duration, for_at_most: Duration) -> (u16, std::thread::JoinHandle<usize>) {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let peer = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut seen = [0u8; 4096];
            let _ = std::io::Read::read(&mut stream, &mut seen);
            let started = std::time::Instant::now();
            let mut sent = 0usize;
            if std::io::Write::write_all(&mut stream, b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 100000\r\n\r\n").is_err() {
                return sent;
            }
            while started.elapsed() < for_at_most && std::io::Write::write_all(&mut stream, b"x").is_ok() {
                sent += 1;
                std::thread::sleep(gap);
            }
            sent
        });
        (port, peer)
    }

    fn a_site_that_never_takes_the_connection() -> (u16, std::net::TcpListener, Vec<std::net::TcpStream>, Option<std::io::ErrorKind>) {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let mut queued = Vec::new();
        let mut stopped_by = None;
        while queued.len() < 4096 {
            match std::net::TcpStream::connect_timeout(&address, Duration::from_millis(200)) {
                Ok(stream) => queued.push(stream),
                Err(why) => {
                    stopped_by = Some(why.kind());
                    break;
                }
            }
        }
        (address.port(), listener, queued, stopped_by)
    }

    #[test]
    fn a_site_that_never_takes_the_connection_is_given_up_at_the_connect_bound_and_said_to_be_unreachable() {
        let (port, _listener, queued, stopped_by) = a_site_that_never_takes_the_connection();
        assert!(queued.len() < 4096 && stopped_by == Some(std::io::ErrorKind::TimedOut), "the control failed: the queue was not filled to a connect that waits ({} taken, stopped by {stopped_by:?}), so nothing here waits on a connect", queued.len());
        for turn_bound in [false, true] {
            let settings = Settings {
                timeout: Duration::from_secs(30),
                connect: Duration::from_secs(1),
                turn_bound,
                allowlist: Allowlist::parse(&[format!("127.0.0.1:{port}")]).unwrap(),
                ..Settings::from_config(crate::config::built_in())
            };
            let args = json!({"url": format!("http://127.0.0.1:{port}/page")});
            let started = std::time::Instant::now();
            let why = fetch_with(settings, args.as_object().unwrap()).expect_err("a site that never took the connection was read");
            let took = started.elapsed();
            eprintln!("measured a connect that never completes (turn bound {turn_bound}): answered after {took:?}: {why}");
            assert!(took < Duration::from_secs(15), "a connect that never completes held WebFetch for {took:?}, toward its 30 s total and past its 1 s connect bound");
            assert!(why.contains("connection timed out") && why.contains("did not take the connection within 1 seconds") && !why.contains("--timeout"), "the fetch did not say the site never took the connection: {why}");
        }
    }

    #[test]
    fn with_no_timeout_set_a_page_that_trickles_inside_the_idle_bound_is_cut_at_the_default_total() {
        let (port, peer) = a_page_that_trickles_a_byte_at_a_time(Duration::from_millis(500), Duration::from_secs(330));
        let settings = Settings {
            allowlist: Allowlist::parse(&[format!("127.0.0.1:{port}")]).unwrap(),
            ..Settings::from_config(crate::config::built_in())
        };
        let args = json!({"url": format!("http://127.0.0.1:{port}/page")});
        let started = std::time::Instant::now();
        let (sent, got) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sent.send(fetch_with(settings, args.as_object().unwrap()).map(|_| ()));
        });
        let answer = got.recv_timeout(Duration::from_secs(300));
        let took = started.elapsed();
        eprintln!("measured a trickling page under the default total: answered {:?} after {took:?}", answer.as_ref().map(|answer| answer.as_ref().err().cloned()));
        let answer = answer.expect("with no `web.timeout_secs` a page trickling inside every idle window held WebFetch past 300 s");
        let why = answer.expect_err("a page cut off at the default total was accepted as whole");
        let _ = peer.join();
        assert!(took >= Duration::from_secs(110) && why.contains("took too long") && why.contains("within 120 seconds"), "the fetch was not cut at the default 120 s total after {took:?}, or did not say so: {why}");
    }

    #[test]
    fn a_search_that_takes_too_long_names_the_search_provider_and_never_offers_more_than_the_most() {
        let (port, peer) = a_page_that_trickles_a_byte_at_a_time(Duration::from_millis(200), Duration::from_secs(10));
        let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(1)).build().unwrap();
        let error = block_on(async { client.get(format!("http://127.0.0.1:{port}/")).send().await?.bytes().await }).unwrap().expect_err("a trickle read whole in a second");
        drop(peer);
        assert!(error.is_timeout(), "the control failed: the error is not a timeout: {error}");
        let at = |secs: u64| Settings { timeout: Duration::from_secs(secs), ..Settings::from_config(crate::config::built_in()) };
        let search = at(120).search_unanswered(&error);
        assert!(search.contains("the search provider took too long") && !search.contains("the page") && search.contains("up to 300 seconds"), "{search}");
        let most = at(300).search_unanswered(&error);
        assert!(most.contains("within 300 seconds") && !most.contains("allow up to"), "a call already at the most `web.timeout_secs` allows was offered more: {most}");
    }

    #[test]
    fn a_name_lookup_that_does_not_answer_is_held_to_the_same_total() {
        let public = vec![std::net::SocketAddr::from(([203, 0, 113, 9], 443))];
        let started = std::time::Instant::now();
        let slow = crate::security::local::with_a_slow_resolution(Ok(public.clone()), Duration::from_secs(4), || the_address_a_name_may_reach("pages.example.test", 443, Duration::from_secs(1)));
        let took = started.elapsed();
        let quick = crate::security::local::with_a_slow_resolution(Ok(public.clone()), Duration::ZERO, || the_address_a_name_may_reach("pages.example.test", 443, Duration::from_secs(1)));
        assert_eq!(quick, Ok(Some(public[0])), "the control failed: a lookup inside the bound did not answer");
        eprintln!("measured a name lookup that takes 4 s against a 1 s total: answered after {took:?}: {slow:?}");
        assert!(took < Duration::from_secs(3), "a name lookup that does not answer held the web call for {took:?}, past its total");
        assert!(slow.as_ref().is_err_and(|why| why.contains("took longer than the call may run") && why.contains("do not retry") && !why.contains("Try again")), "a lookup that used up the call's time invites a retry: {slow:?}");
    }

    #[test]
    fn with_no_timeout_set_a_fetch_and_a_search_have_a_total_bound() {
        let settings = Settings::from_config(crate::config::built_in());
        assert_eq!(settings.timeout, WEB_TOTAL, "with no `web.timeout_secs` a web call has no total, so a page sending a byte inside every idle window holds it to max_content_bytes");
    }

    #[test]
    fn a_page_that_trickles_inside_the_idle_bound_is_cut_at_the_total_and_told_it_took_too_long() {
        let (port, peer) = a_page_that_trickles_a_byte_at_a_time(Duration::from_millis(200), Duration::from_secs(60));
        let settings = Settings {
            timeout: Duration::from_secs(2),
            read_idle: Duration::from_secs(1),
            connect: WEB_CONNECT,
            allowlist: Allowlist::parse(&[format!("127.0.0.1:{port}")]).unwrap(),
            ..Settings::from_config(crate::config::built_in())
        };
        let args = json!({"url": format!("http://127.0.0.1:{port}/page")});
        let started = std::time::Instant::now();
        let (sent, got) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sent.send(fetch_with(settings, args.as_object().unwrap()).map(|_| ()));
        });
        let answer = got.recv_timeout(Duration::from_secs(30));
        let took = started.elapsed();
        let trickled = peer.join().unwrap();
        eprintln!("measured a trickling page: {trickled} bytes sent, the fetch answered after {took:?}");
        assert!(trickled >= 5, "the control failed: the page did not keep trickling inside the idle bound, so this measures nothing ({trickled} bytes)");
        let answer = answer.expect("a page trickling a byte inside every idle window held WebFetch past its total");
        let why = answer.expect_err("a page cut off at the total was accepted as whole");
        assert!(why.contains("took too long") && why.contains("2 seconds") && why.contains("do not retry"), "the fetch did not say plainly that the page took too long: {why}");
    }
}


#[cfg(test)]
mod content_type_case {
 use super::*;
 fn fetched(kind: &str) -> Map<String,Value> {
  use std::io::{Read,Write};
  let listener=std::net::TcpListener::bind("127.0.0.1:0").unwrap();
  let port=listener.local_addr().unwrap().port();
  let kind=kind.to_owned();
  let peer=std::thread::spawn(move || {
   let(mut socket,_)=listener.accept().unwrap();
   socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
   let mut request=[0;8192];let _=socket.read(&mut request);
   let body="<html><head><title>Known page</title></head><body><h1>Heading</h1><p>Body text</p></body></html>";
   write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
  });
  let settings=Settings {redactor: Default::default(), provider:"none".into(),base_url:None,api_key:None,timeout:Duration::from_secs(3),turn_bound:false,max_content_bytes:1024,user_agent:"fixture".into(),allowlist:Allowlist::parse(&[format!("127.0.0.1:{port}")]).unwrap(),read_idle:Duration::from_secs(1),connect:WEB_CONNECT};
  let args=json!({"url":format!("http://127.0.0.1:{port}/"),"extract_depth":"markdown"});
  let out=fetch_with(settings,args.as_object().unwrap()).unwrap();peer.join().unwrap();out
 }
 #[test]
 fn lowercase_control_extracts_markdown() {
  let out=fetched("text/html; charset=utf-8");println!("lowercase: {out:?}");
  assert!(out["content"].as_str().unwrap().contains("# Heading"));
  assert!(!out["content"].as_str().unwrap().contains("<html>"));
 }
 #[test]
 fn mixed_case_type_extracts_the_same_markdown() {
  let out=fetched("Text/HTML; charset=utf-8");println!("mixed case: {out:?}");
  assert!(out["content"].as_str().unwrap().contains("# Heading"),"markdown extraction returned HTML: {}",out["content"]);
 }
}

#[cfg(test)]
mod relative_redirects {
    use super::*;

    #[test]
    fn the_redirect_address_is_resolved_as_the_manual_teaches() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let peer = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut bytes = [0; 4096];
            assert!(socket.read(&mut bytes).unwrap() > 0);
            socket.write_all(b"HTTP/1.1 302 Found\r\nLocation: ../next?fixture=1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        let settings = Settings {
            redactor: Default::default(), provider: "none".into(), base_url: None, api_key: None,
            timeout: Duration::from_secs(2), turn_bound: false, max_content_bytes: 1024,
            user_agent: "fixture".into(), read_idle: Duration::from_secs(2),
            connect: WEB_CONNECT,
            allowlist: Allowlist::parse(&[address.to_string()]).unwrap(),
        };
        let args = json!({"url": format!("http://{address}/folder/page")});
        let result = fetch_with(settings, args.as_object().unwrap());
        peer.join().unwrap();
        assert_eq!(result.unwrap()["redirect_to"], format!("http://{address}/next?fixture=1"));
        let manual = include_str!("../../docs/manual.md");
        let fetch = manual.split("### WebFetch").nth(1).unwrap().split("### Scan").next().unwrap();
        assert!(fetch.contains("`redirect_to` containing the address resolved against the requested URL"), "the manual does not teach the resolved redirect address");
    }
}

pub(crate) fn take_search_spend() -> Vec<(String, Map<String, Value>)> {
    search_auto::take_search_spend()
}

#[cfg(test)]
mod a_configured_provider_named_by_a_name {
    use super::*;

    fn settings_for(base_url: String) -> Settings {
        Settings {
            redactor: Default::default(), provider: "searxng".into(), base_url: Some(base_url), api_key: None,
            timeout: Duration::from_secs(10), turn_bound: false, max_content_bytes: 5 * 1024 * 1024,
            user_agent: "resolute-fixture".into(), allowlist: crate::security::egress::from_config(crate::config::built_in()), read_idle: Duration::from_secs(10),
            connect: WEB_CONNECT,
        }
    }

    #[test]
    fn localhost_provider_pins_both_loopbacks_without_resolving_a_name() {
        let settings = settings_for("http://localhost:8888/".into());
        let url = reqwest::Url::parse(settings.base_url.as_deref().unwrap()).unwrap();
        let (_, _, pinned) = provider_destination(&settings, &url).unwrap();
        assert_eq!(pinned, vec!["127.0.0.1:8888".parse::<std::net::SocketAddr>().unwrap(), "[::1]:8888".parse().unwrap()]);
        let literal = settings_for("http://127.0.0.1:8888/".into());
        let (_, _, pinned) = provider_destination(&literal, &reqwest::Url::parse(literal.base_url.as_deref().unwrap()).unwrap()).unwrap();
        assert_eq!(pinned, vec!["127.0.0.1:8888".parse::<std::net::SocketAddr>().unwrap()]);
    }

    #[test]
    fn localhost_provider_reaches_an_ipv6_only_listener() {
        use std::io::{Read, Write};
        let listener = match std::net::TcpListener::bind("[::1]:0") {
            Ok(listener) => listener,
            Err(why) => {
                crate::enforcement::stood_down("IPv6 loopback search provider", Some(&why.to_string()), "cargo test --lib localhost_provider_reaches_an_ipv6_only_listener -- --nocapture");
                return;
            }
        };
        let port = listener.local_addr().unwrap().port();
        let ipv4 = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let peer = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(why) if why.kind() == std::io::ErrorKind::WouldBlock && std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
                    Err(_) => return false,
                }
            };
            stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") && request.len() < 16384 {
                let mut byte = [0];
                if stream.read(&mut byte).unwrap_or(0) == 0 { return false; }
                request.push(byte[0]);
            }
            let body = r#"{"results":[{"title":"Found","url":"https://example.org/","content":"loopback answered"}]}"#;
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).is_ok()
        });
        drop(ipv4);
        let mut settings = settings_for(format!("http://localhost:{port}/"));
        settings.timeout = Duration::from_secs(3);
        let reached = searxng(&settings, "fixture", 1);
        let answered = peer.join().unwrap();
        assert!(answered && reached.as_ref().is_ok_and(|results| results.len() == 1), "{reached:?}");
    }

    #[test]
    fn a_provider_written_as_a_name_is_held_to_the_private_network_check_and_one_written_as_its_address_is_reached() {
        let body = r#"{"results":[{"title":"Found","url":"https://example.org/","content":"the engine answered"}]}"#.to_string();
        let (url, peer) = crate::security::outbound::peer_reply_for_bound("application/json", body);
        let port = reqwest::Url::parse(&url).unwrap().port().unwrap();
        let reached = searxng(&settings_for(url.clone()), "control", 1);
        let _ = peer.join();
        assert!(reached.is_ok(), "the control failed: the operator's provider written as its own address was not reached: {reached:?}");
        let named = searxng(&settings_for(format!("http://ip6-localhost:{port}/")), "named", 1);
        let refused = named.as_ref().err().cloned().unwrap_or_default();
        assert!(refused.contains("resolves to") || refused.contains("could not be looked up"), "a provider named by a name was trusted with whatever address the name answered: {named:?}");
    }
}

#[cfg(test)]
mod fetch_cause_tests {
    #[test]
    fn a_configured_search_failure_keeps_the_cause_without_private_url_or_header_text() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let endpoint = format!("http://{}@{address}/opaque-path-ticket?ticket=opaque-query-ticket#private-fragment", ["private-user", "private-pass"].join(":"));
        let config = crate::config::from_str_for_test(&format!("[web.search]\nprovider = \"tavily\"\nbase_url = {endpoint:?}\napi_key = \"configured-header-marker\"\n"));
        let mut settings = super::Settings::from_config(&config);
        settings.allowlist = crate::security::egress::Allowlist::parse(&[address.to_string()]).unwrap();
        let invalid = super::post_json(&settings, "opaque-path-ticket?ticket=opaque-query-ticket", super::Auth::Header("x-fixture-key", "configured-header-marker"), serde_json::json!({"query":"control"})).unwrap_err();
        assert!(invalid.contains("configured endpoint is not a URL") && !invalid.contains("opaque-"), "{invalid}");
        let why = super::post_json(&settings, &endpoint, super::Auth::Header("x-fixture-key", "configured-header-marker"), serde_json::json!({"query":"control"})).unwrap_err();
        assert!(why.to_lowercase().contains("connection refused"), "{why}");
        for secret in ["private-user", "private-pass", "opaque-path-ticket", "opaque-query-ticket", "private-fragment", "configured-header-marker", "http://", "127.0.0.1"] {
            assert!(!why.contains(secret), "{secret} reached the model-bound tool error: {why}");
        }
    }

    #[test]
    fn an_unreachable_fetch_preserves_its_connection_cause() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let err = runtime.block_on(reqwest::Client::builder().no_proxy().build().unwrap().get(&address).send()).unwrap_err();
        let settings = super::Settings::from_config(&crate::config::from_str_for_test(""));
        let said = settings.unanswered(&err);
        assert!(said.to_lowercase().contains("connection refused"), "{said}");
        assert!(!said.contains(&address), "{said}");
        assert!(said.to_lowercase().contains("connect"), "{said}");
    }
}
