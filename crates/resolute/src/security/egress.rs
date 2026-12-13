pub(crate) fn restriction_refusal(tool: &str, host: &str) -> String {
    format!("{tool}: {host} is not in network.egress_allowlist")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub host: String,
    pub port: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuleError {
    MissingPort { entry: String },
    BadPort { entry: String, found: String },
    EmptyHost { entry: String },
    BadWildcard { entry: String },
}

impl std::fmt::Display for RuleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RuleError::MissingPort { entry } => write!(
                f,
                "egress_allowlist entry `{entry}` has no port. Port is required, \
                 e.g. `api.openrouter.ai:443`. The operator must add a port to this entry in config.toml. The manual explains network access under \"When network access is refused\"."
            ),
            RuleError::BadPort { entry, found } => write!(
                f,
                "egress_allowlist entry `{entry}` has port `{found}`, which is not a \
                 number between 1 and 65535. The operator must repair this entry in config.toml. The manual explains network access under \"When network access is refused\"."
            ),
            RuleError::EmptyHost { entry } => {
                write!(f, "egress_allowlist entry `{entry}` has no host. The operator must add a host to this entry in config.toml. The manual explains network access under \"When network access is refused\".")
            }
            RuleError::BadWildcard { entry } => write!(
                f,
                "egress_allowlist entry `{entry}` uses a wildcard that is not a leading \
                 `*.` label. Only subdomain wildcards are supported, e.g. `*.github.com:443`. The operator must repair this entry in config.toml. The manual explains network access under \"When network access is refused\"."
            ),
        }
    }
}

impl Rule {
    pub fn parse(entry: &str) -> Result<Rule, RuleError> {
        let entry_trimmed = entry.trim();
        let Some((host, port)) = entry_trimmed.rsplit_once(':') else {
            return Err(RuleError::MissingPort {
                entry: entry.to_string(),
            });
        };
        let host = host.trim().to_ascii_lowercase();
        let host = host.strip_prefix('[').and_then(|inner| inner.strip_suffix(']')).map(str::to_string).unwrap_or(host);
        let host = host.trim_end_matches('.').to_string();
        if host.is_empty() {
            return Err(RuleError::EmptyHost {
                entry: entry.to_string(),
            });
        }
        let wildcards = host.matches('*').count();
        if wildcards > 1 || (wildcards == 1 && !host.starts_with("*.")) {
            return Err(RuleError::BadWildcard {
                entry: entry.to_string(),
            });
        }
        let port: u16 = port.trim().parse().map_err(|_| RuleError::BadPort {
            entry: entry.to_string(),
            found: port.trim().to_string(),
        })?;
        if port == 0 {
            return Err(RuleError::BadPort {
                entry: entry.to_string(),
                found: port.to_string(),
            });
        }
        Ok(Rule { host, port })
    }

    pub fn permits(&self, host: &str, port: u16) -> bool {
        if port != self.port {
            return false;
        }
        let host = host.trim().to_ascii_lowercase();
        match self.host.strip_prefix("*.") {
            Some(suffix) => host == suffix || host.ends_with(&format!(".{suffix}")),
            None => host == self.host || unbracketed_ipv6(&host) == Some(self.host.as_str())
                || unbracketed_ipv6(&self.host) == Some(host.as_str()),
        }
    }
}

fn unbracketed_ipv6(host: &str) -> Option<&str> {
    let address = host.strip_prefix('[')?.strip_suffix(']')?;
    address.parse::<std::net::Ipv6Addr>().is_ok().then_some(address)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    NotConfigured,
    #[default]
    Configured,
    Unreadable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConnectionAudit {
    path: std::path::PathBuf,
    session: String,
    call: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Allowlist {
    pub rules: Vec<Rule>,
    source: Source,
    full_egress_limit: Option<Vec<Rule>>,
    audit: Option<ConnectionAudit>,
    pub(crate) private_lease: Option<super::private_egress::Lease>,
}

impl Allowlist {
    pub fn parse(entries: &[String]) -> Result<Allowlist, RuleError> {
        Ok(Allowlist {
            audit: None,
            private_lease: None,
            full_egress_limit: None,
            rules: entries
                .iter()
                .map(|e| Rule::parse(e))
                .collect::<Result<Vec<_>, _>>()?,
            source: Source::Configured,
        })
    }

    pub fn from_handover(text: &str) -> Result<Allowlist, RuleError> {
        match text.trim() {
            "unconfigured" => Ok(from_config(crate::config::built_in())),
            "closed" => Ok(Self::nothing()),
            _ => {
                let entries = text.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_owned).collect::<Vec<_>>();
                Self::parse(&entries)
            },
        }
    }

    pub fn nothing() -> Allowlist {
        Allowlist {
            rules: Vec::new(),
            source: Source::Configured,
            audit: None,
            private_lease: None,
            full_egress_limit: None,
        }
    }

    pub fn from_unreadable_configuration() -> Allowlist {
        Allowlist {
            rules: Vec::new(),
            source: Source::Unreadable,
            audit: None,
            private_lease: None,
            full_egress_limit: None,
        }
    }

    pub fn with_connection_audit(mut self, path: &std::path::Path, session: &str, call: &str) -> Self {
        self.audit = Some(ConnectionAudit { path: path.to_path_buf(), session: session.into(), call: call.into() });
        self
    }

    pub fn connection_audit(&self) -> Option<serde_json::Value> {
        use std::os::unix::ffi::OsStrExt;
        self.audit.as_ref().map(|audit| serde_json::json!({"path":audit.path.as_os_str().as_bytes(), "session":audit.session, "call":audit.call}))
    }

    pub fn set_connection_audit(&mut self, audit: Option<serde_json::Value>) -> Result<(), String> {
        use std::os::unix::ffi::OsStringExt;
        self.audit = match audit {
            Some(audit) => {
                let path: Vec<u8> = serde_json::from_value(audit["path"].clone()).map_err(|why| format!("the egress audit path cannot be read: {why}"))?;
                let session = audit["session"].as_str().ok_or("the egress audit session is missing")?;
                let call = audit["call"].as_str().ok_or("the egress audit call is missing")?;
                Some(ConnectionAudit { path: std::ffi::OsString::from_vec(path).into(), session: session.into(), call: call.into() })
            }
            None => None,
        };
        Ok(())
    }

    pub fn private_lease_handover(&self) -> Option<serde_json::Value> {
        self.private_lease.as_ref().map(super::private_egress::Lease::handover)
    }

    pub fn set_private_lease_handover(&mut self, value: serde_json::Value) -> Result<(), String> {
        self.private_lease = Some(super::private_egress::Lease::from_handover(value)
            .ok_or("the private egress handover is invalid")?);
        Ok(())
    }

    pub(crate) fn record_private_connection(&self, destination: &super::private_egress::Destination, decision: &str) -> std::io::Result<()> {
        if self.audit.is_none() {
            return Err(std::io::Error::other("The private connection cannot be recorded. The operator can restore the session audit log and approve a fresh call."));
        }
        self.record_connection(&destination.host, destination.peer.port(), Some(destination.peer), decision)
    }

    pub fn record_connection(&self, host: &str, port: u16, address: Option<std::net::SocketAddr>, decision: &str) -> std::io::Result<()> {
        let Some(audit) = &self.audit else { return Ok(()); };
        let record = serde_json::json!({"event":"network_connection", "session_id":audit.session, "call_id":audit.call, "host":host, "port":port, "address":address.map(|address| address.to_string()), "decision":decision});
        #[cfg(test)]
        let injected = FAIL_DECISION.with(|held| held.get() == Some(decision));
        #[cfg(not(test))]
        let injected = false;
        let written = if injected { Err(std::io::Error::other("injected decision-write failure; the operator must make the data folder writable")) } else { crate::daemon::log::DaemonLog::open(&audit.path, false).and_then(|log| log.write_recorded(&record.to_string())) };
        if written.is_err() && decision.starts_with("refused_") {
            let redactor = crate::sandbox::redaction::Redactor::new();
            let mut record = record.clone();
            record["decision"] = serde_json::json!("refused_unrecordable");
            record["refused_decision"] = serde_json::json!(decision);
            let fallback = redactor.redact(&record.to_string()).0;
            let fallback: String = fallback.chars().filter(|ch| !ch.is_control() && !crate::cli::ui::sanitize::reorders_or_hides(*ch)).collect();
            use std::io::Write;
            let _ = writeln!(std::io::stderr().lock(), "{fallback}");
        }
        written
    }

    pub fn is_configured(&self) -> bool {
        self.source == Source::Configured
    }

    pub fn configuration_is_unreadable(&self) -> bool {
        self.source == Source::Unreadable
    }

    pub fn intersect_destinations(&self, other: &Self) -> Self {
        fn covers_network_rule(outer: &Rule, inner: &Rule) -> bool {
            if outer.port != inner.port { return false; }
            match (outer.host.strip_prefix("*."), inner.host.strip_prefix("*.")) {
                (Some(_), Some(suffix)) => outer.permits(suffix, inner.port),
                (None, Some(_)) => false,
                (_, None) => outer.permits(&inner.host, inner.port),
            }
        }
        fn common_destinations(left: &[Rule], right: &[Rule]) -> Vec<Rule> {
            let mut rules = Vec::new();
            for a in left {
                for b in right {
                    let narrower = if covers_network_rule(a, b) { Some(b) }
                        else if covers_network_rule(b, a) { Some(a) }
                        else { None };
                    if let Some(rule) = narrower && !rules.contains(rule) { rules.push(rule.clone()); }
                }
            }
            rules
        }
        let rules = match (self.source, other.source) {
            (Source::NotConfigured, _) => other.rules.clone(),
            (_, Source::NotConfigured) => self.rules.clone(),
            _ => common_destinations(&self.rules, &other.rules),
        };
        let full_egress_limit = match (self.current_full_egress_limit(), other.current_full_egress_limit()) {
            (Some(left), Some(right)) => Some(common_destinations(&left, &right)),
            (Some(limit), None) | (None, Some(limit)) => Some(limit),
            (None, None) => None,
        };
        let source = if self.configuration_is_unreadable() || other.configuration_is_unreadable() { Source::Unreadable }
            else if self.is_configured() || other.is_configured() { Source::Configured }
            else { Source::NotConfigured };
        let ordinary_limit = match source { Source::NotConfigured => None, _ => Some(rules.clone()) };
        Self { rules, source, full_egress_limit: if full_egress_limit == ordinary_limit { None } else { full_egress_limit }, audit: self.audit.clone().or_else(|| other.audit.clone()), private_lease: None }
    }

    fn current_full_egress_limit(&self) -> Option<Vec<Rule>> {
        self.full_egress_limit.clone().or_else(|| match self.source {
            Source::NotConfigured => None,
            Source::Configured => Some(self.rules.clone()),
            Source::Unreadable => Some(Vec::new()),
        })
    }

    pub fn permits_full_egress(&self, host: &str, port: u16) -> bool {
        if self.configuration_is_unreadable() { return false; }
        match self.current_full_egress_limit() {
            None => true,
            Some(rules) => rules.iter().any(|rule| rule.permits(host, port)),
        }
    }

    pub fn permits(&self, host: &str, port: u16) -> bool {
        self.rules.iter().any(|rule| rule.permits(host, port))
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }
}

pub use crate::sandbox::manifest::Egress;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny(&'static str),
}

pub const DENY_NO_NETWORK: &str = "Tool has no network permission (network.egress = none).";
pub const DENY_NOT_ALLOWLISTED: &str =
    "Host is not in the egress allowlist. The operator may deliberately add it to [network] egress_allowlist to permit it.";

pub fn decide(egress: Egress, allowlist: &Allowlist, host: &str, port: u16) -> Decision {
    match egress {
        Egress::None => Decision::Deny(DENY_NO_NETWORK),
        Egress::Allowlist => {
            if allowlist.permits_full_egress(host, port) {
                Decision::Allow
            } else {
                Decision::Deny(DENY_NOT_ALLOWLISTED)
            }
        }
        Egress::Full => Decision::Allow,
    }
}

pub fn default_egress(tool: &str) -> Egress {
    match tool {
        "WebSearch" | "WebFetch" => Egress::Full,
        "Bash" => Egress::Allowlist,
        _ => Egress::None,
    }
}

pub const ALLOWLIST_KEY: &str = "network.egress_allowlist";

pub fn readable_rules(entries: &[String]) -> (Vec<Rule>, Vec<RuleError>) {
    let mut rules = Vec::new();
    let mut refused = Vec::new();
    for entry in entries {
        match Rule::parse(entry) {
            Ok(rule) => rules.push(rule),
            Err(why) => refused.push(why),
        }
    }
    (rules, refused)
}

fn configured_entries(config: &crate::config::Config) -> Option<Vec<String>> {
    let nodes = config.written_in_a_layer(ALLOWLIST_KEY)?.node.as_array()?;
    Some(
        nodes
            .iter()
            .filter_map(|n| n.as_str().map(str::to_owned))
            .collect(),
    )
}

pub fn refuse_unreadable_entries(
    table: &mut crate::config::value::Table,
    diags: &mut crate::config::diag::Diagnostics,
) {
    let Some(entry) = crate::config::value::get_mut(table, ALLOWLIST_KEY) else {
        return;
    };
    let origin = entry.origin.describe();
    let crate::config::value::Node::Array(items) = &mut entry.node else {
        return;
    };
    let mut kept = Vec::with_capacity(items.len());
    for item in items.drain(..) {
        match item.as_str().map(Rule::parse) {
            Some(Err(why)) => diags.warn(format!(
                "{why} It is in {origin}, it permits nothing, and the rest of \
                 `{ALLOWLIST_KEY}` still applies."
            )),
            _ => kept.push(item),
        }
    }
    *items = kept;
}

pub fn from_config(config: &crate::config::Config) -> Allowlist {
    let Some(entries) = configured_entries(config) else {
        return Allowlist { rules: Vec::new(), source: Source::NotConfigured, full_egress_limit: None, audit: None, private_lease: None };
    };
    let (rules, _) = readable_rules(&entries);
    Allowlist {
        rules,
        source: Source::Configured,
        full_egress_limit: None,
        audit: None,
        private_lease: None,
    }
}

pub fn egress_is_enforced_for(confinement: &crate::sandbox::run::Confinement) -> bool {
    confinement.deny_network || confinement.egress_bridge
}

pub fn proxy_env_can_bypass() -> bool {
    !egress_is_enforced_for(&crate::sandbox::run::Confinement::standard())
}

pub static PROXY_VARS: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "SOCKS_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
];

#[cfg(test)]
mod tests {
    fn assert_empty_constructor_is_closed(closed: Allowlist) {
        use crate::security::bridge;
        let open = from_config(&crate::config::from_str_for_test(""));
        assert!(matches!(bridge::verdict(&open, "CONNECT api.example.org:443 HTTP/1.1"), bridge::Verdict::Forward(_)));
        assert!(closed.is_configured(), "an empty constructor has unconfigured authority");
        assert!(matches!(bridge::verdict(&closed, "CONNECT api.example.org:443 HTTP/1.1"), bridge::Verdict::Refuse(_)), "an empty constructor forwarded a CONNECT");
        eprintln!("measured open operator-setting control and closed empty-constructor CONNECT verdict");
    }

    #[test]
    fn empty_constructor_parse_is_closed() {
        assert_empty_constructor_is_closed(Allowlist::parse(&[]).unwrap());
    }

    #[test]
    fn empty_constructor_default_is_closed() {
        assert_empty_constructor_is_closed(Allowlist::default());
    }

    #[test]
    fn an_absent_operator_setting_is_the_identity_when_session_policy_is_narrowed() {
        let open = from_config(crate::config::built_in());
        let restricted = Allowlist::parse(&["example.com:443".into()]).unwrap();
        for narrowed in [open.intersect_destinations(&restricted), restricted.intersect_destinations(&open)] {
            assert!(narrowed.permits("example.com", 443));
            assert!(narrowed.permits_full_egress("example.com", 443));
            assert!(!narrowed.permits_full_egress("elsewhere.com", 443));
        }
        assert!(!open.intersect_destinations(&Allowlist::nothing()).permits_full_egress("example.com", 443));
    }

    #[test]
    fn fresh_bash_reaches_public_hosts_and_an_operator_can_restrict_it() {
        let fresh = from_config(&crate::config::from_str_for_test(""));
        assert_eq!(decide(Egress::Allowlist, &fresh, "example.com", 443), Decision::Allow);
        let restricted = Allowlist::parse(&["example.org:443".into()]).unwrap();
        assert_eq!(decide(Egress::Allowlist, &restricted, "example.com", 443), Decision::Deny(DENY_NOT_ALLOWLISTED));
        assert_eq!(decide(Egress::None, &fresh, "example.com", 443), Decision::Deny(DENY_NO_NETWORK));
        assert!(!Allowlist::from_unreadable_configuration().permits_full_egress("example.com", 443));
    }

    #[test]
    fn readable_rules_keeps_the_entries_it_can_read_and_names_the_ones_it_cannot() {
        let entries = vec![
            "api.example.com:443".to_string(),
            "typo-no-port".to_string(),
            "*.example.org:80".to_string(),
        ];
        let (rules, refused) = readable_rules(&entries);
        assert_eq!(
            rules.len(),
            2,
            "an entry the allowlist parser could not read took readable ones with it"
        );
        assert!(rules.iter().any(|rule| rule.permits("api.example.com", 443)));
        assert!(rules.iter().any(|rule| rule.permits("a.example.org", 80)));
        assert_eq!(refused.len(), 1, "the unreadable entry was not reported");
        assert!(
            refused[0].to_string().contains("typo-no-port"),
            "the refusal does not name the entry an operator has to go and \
             correct: {}",
            refused[0]
        );
    }

    #[test]
    fn a_configured_allowlist_carries_only_the_entries_the_product_can_read() {
        let config = crate::config::from_str_for_test(
            "[network]\negress_allowlist = [\"api.example.com:443\", \"typo-no-port\"]\n",
        );
        let list = from_config(&config);
        assert!(
            list.is_configured(),
            "an operator who wrote the key reads as one who did not"
        );
        assert_eq!(
            list.rules.len(),
            1,
            "one entry the allowlist parser could not read emptied the operator's list"
        );
        assert!(list.permits("api.example.com", 443));
        assert!(!list.permits("elsewhere.example.com", 443));
    }

    #[test]
    fn an_empty_parsed_list_is_a_configured_restriction() {
        assert!(
            Allowlist::parse(&[]).expect("an empty list parses").is_configured(),
            "an explicitly empty list gained unconfigured authority"
        );
        assert!(
            Allowlist::parse(&["api.example.com:443".to_string()])
                .expect("one readable entry parses")
                .is_configured(),
            "a list somebody wrote reads as no restriction at all"
        );
    }

    #[test]
    fn control_an_absent_allowlist_is_not_a_configured_one() {
        let config = crate::config::from_str_for_test("");
        let list = from_config(&config);
        assert!(!list.is_configured());
        assert!(list.rules.is_empty());
    }

    #[test]
    fn only_this_module_builds_the_allowlist_from_config() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut offenders = Vec::new();
        let mut checked = 0;
        walk_rs(&root, &mut |path| {
            let Ok(text) = std::fs::read_to_string(path) else {
                return;
            };
            checked += 1;
            let shipping = crate::reachability::strip_test_blocks(&text);
            if path.ends_with("security/egress.rs")
                || !shipping.contains("network.egress_allowlist")
            {
                return;
            }
            offenders.push(path.display().to_string());
        });
        assert!(
            checked > 100,
            "the walk read {checked} files, so it is not reading the tree"
        );
        assert!(
            offenders.is_empty(),
            "these build an egress allowlist without going through `egress::from_config`, so \
             the MCP endpoints will not reach them: {offenders:?}"
        );
    }

    fn walk_rs(dir: &std::path::Path, visit: &mut impl FnMut(&std::path::Path)) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk_rs(&path, visit);
            } else if path.extension().is_some_and(|e| e == "rs") {
                visit(&path);
            }
        }
    }
    use super::*;

    fn allowlist(entries: &[&str]) -> Allowlist {
        Allowlist::parse(&entries.iter().map(|e| e.to_string()).collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn a_tool_with_no_network_permission_is_refused_whatever_the_allowlist_says() {
        let permissive = allowlist(&["api.openrouter.ai:443"]);
        assert_eq!(
            decide(Egress::None, &permissive, "api.openrouter.ai", 443),
            Decision::Deny(DENY_NO_NETWORK)
        );
    }

    #[test]
    fn an_explicitly_empty_allowlist_denies_everything_for_an_allowlist_tool() {
        let empty = Allowlist::nothing();
        assert!(empty.is_empty());
        assert_eq!(
            decide(Egress::Allowlist, &empty, "example.com", 443),
            Decision::Deny(DENY_NOT_ALLOWLISTED)
        );
    }

    #[test]
    fn the_default_for_an_unlisted_tool_is_no_network() {
        assert_eq!(default_egress("Read"), Egress::None);
        assert_eq!(default_egress("Write"), Egress::None);
        assert_eq!(default_egress("SomeCommunityTool"), Egress::None);
    }

    #[test]
    fn the_three_declared_tools_get_the_permissions_declared_for_them() {
        assert_eq!(default_egress("WebSearch"), Egress::Full);
        assert_eq!(default_egress("WebFetch"), Egress::Full);
        assert_eq!(default_egress("Bash"), Egress::Allowlist);
    }

    #[test]
    fn an_exact_host_and_port_is_allowed() {
        let list = allowlist(&["api.openrouter.ai:443"]);
        assert_eq!(
            decide(Egress::Allowlist, &list, "api.openrouter.ai", 443),
            Decision::Allow
        );
    }

    #[test]
    fn the_same_host_on_a_different_port_is_refused() {
        let list = allowlist(&["api.openrouter.ai:443"]);
        assert_eq!(
            decide(Egress::Allowlist, &list, "api.openrouter.ai", 22),
            Decision::Deny(DENY_NOT_ALLOWLISTED)
        );
        assert!(!list.permits("api.openrouter.ai", 80));
    }

    #[test]
    fn a_subdomain_wildcard_covers_subdomains_and_the_apex() {
        let list = allowlist(&["*.github.com:443"]);
        assert!(list.permits("api.github.com", 443));
        assert!(list.permits("raw.githubusercontent.github.com", 443));
        assert!(list.permits("github.com", 443));
    }

    #[test]
    fn a_wildcard_does_not_match_a_lookalike_suffix() {
        let list = allowlist(&["*.github.com:443"]);
        assert!(!list.permits("notgithub.com", 443));
        assert!(!list.permits("github.com.evil.net", 443));
    }

    #[test]
    fn host_matching_is_case_insensitive() {
        let list = allowlist(&["API.OpenRouter.ai:443"]);
        assert!(list.permits("api.openrouter.ai", 443));
        assert!(list.permits("API.OPENROUTER.AI", 443));
    }

    #[test]
    fn a_full_egress_tool_reaches_any_host() {
        let empty = Allowlist::default();
        assert_eq!(
            decide(Egress::Full, &empty, "anything.example", 8080),
            Decision::Allow
        );
    }

    #[test]
    fn an_entry_without_a_port_is_rejected_rather_than_widened() {
        let err = Rule::parse("api.openrouter.ai").unwrap_err();
        assert!(matches!(err, RuleError::MissingPort { .. }));
        assert!(err.to_string().contains("Port is required"));
    }

    #[test]
    fn a_bad_port_is_rejected_with_the_offending_value() {
        for entry in ["host:https", "host:0", "host:99999", "host:"] {
            let err = Rule::parse(entry).unwrap_err();
            assert!(matches!(err, RuleError::BadPort { .. }), "{entry:?}");
        }
    }

    #[test]
    fn only_a_leading_subdomain_wildcard_is_accepted() {
        assert!(Rule::parse("*.github.com:443").is_ok());
        for entry in [
            "*:443",
            "api-*.github.com:443",
            "*.*.github.com:443",
            "gh*.com:443",
        ] {
            assert!(
                matches!(Rule::parse(entry), Err(RuleError::BadWildcard { .. })),
                "{entry:?} should be refused"
            );
        }
    }

    #[test]
    fn an_empty_host_is_rejected() {
        assert!(matches!(
            Rule::parse(":443"),
            Err(RuleError::EmptyHost { .. })
        ));
    }

    #[test]
    fn one_bad_entry_fails_the_whole_list_rather_than_being_dropped() {
        let entries = vec![
            "api.openrouter.ai:443".to_string(),
            "broken-no-port".to_string(),
        ];
        assert!(Allowlist::parse(&entries).is_err());
    }

    #[test]
    fn a_typical_allowlist_parses_and_behaves() {
        let list = allowlist(&[
            "api.openrouter.ai:443",
            "api.anthropic.com:443",
            "*.github.com:443",
        ]);
        assert_eq!(list.rules.len(), 3);
        assert!(list.permits("api.anthropic.com", 443));
        assert!(list.permits("gist.github.com", 443));
        assert!(!list.permits("evil.example", 443));
    }

    #[test]
    fn a_remote_mcp_servers_host_is_not_opened_to_every_tool() {
        let config = crate::config::from_str_for_test(
            "[network]\negress_allowlist = [\"api.example.com:443\"]\n\n\
             [mcp.servers.notes]\nurl = \"https://mcp.elsewhere.example/sse\"\n\
             transport = \"sse\"\n\n\
             [mcp.servers.remote]\ntransport = \"websocket\"\n\
             url = \"wss://mcp.example.com/socket\"\n",
        );
        let list = from_config(&config);
        assert!(list.permits("api.example.com", 443), "the control failed");
        for host in ["mcp.elsewhere.example", "mcp.example.com"] {
            assert!(
                !list.permits(host, 443),
                "configuring a remote MCP server opened {host} to every tool that goes through the allowlist: {:?}",
                list.rules
            );
        }
    }

    #[test]
    fn a_local_transport_adds_nothing_to_the_allowlist() {
        let config = crate::config::from_str_for_test(
            "[network]\negress_allowlist = [\"api.openrouter.ai:443\"]\n\n\
             [mcp.servers.local]\ncommand = \"a-server\"\n\n\
             [mcp.servers.sock]\ntransport = \"unix\"\nsocket_path = \"/tmp/a.sock\"\n",
        );
        assert_eq!(from_config(&config).rules.len(), 1);
    }

    #[test]
    fn an_unconfigured_allowlist_is_not_created_by_an_mcp_server() {
        let config = crate::config::from_str_for_test(
            "[mcp.servers.remote]\ntransport = \"websocket\"\n\
             url = \"wss://mcp.example.com/socket\"\n",
        );
        assert!(from_config(&config).is_empty());
    }

    #[test]
    fn a_proxy_environment_variable_cannot_widen_the_allowlist() {
        let list = allowlist(&["api.openrouter.ai:443"]);
        for var in PROXY_VARS {
            unsafe { std::env::set_var(var, "http://attacker.example:3128") };
            assert_eq!(
                decide(Egress::Allowlist, &list, "attacker.example", 3128),
                Decision::Deny(DENY_NOT_ALLOWLISTED)
            );
            unsafe { std::env::remove_var(var) };
        }
    }

    #[test]
    fn a_tool_is_not_confined_today_and_a_network_denied_child_is() {
        use crate::sandbox::run::Confinement;
        assert!(!egress_is_enforced_for(&Confinement::standard()));
        assert!(proxy_env_can_bypass());
        assert!(egress_is_enforced_for(
            &Confinement::standard().without_network()
        ));
    }

    #[test]
    fn the_proxy_variable_list_covers_both_cases_of_each_name() {
        for name in ["HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "https_proxy"] {
            assert!(PROXY_VARS.contains(&name), "{name}");
        }
    }
}

#[cfg(test)]
thread_local! { static FAIL_DECISION: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) }; }

#[cfg(test)]
pub(crate) fn with_failed_decision<T>(decision: &'static str, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<&'static str>);
    impl Drop for Restore { fn drop(&mut self) { FAIL_DECISION.with(|held| held.set(self.0)); } }
    let _restore = Restore(FAIL_DECISION.with(|held| held.replace(Some(decision))));
    run()
}
