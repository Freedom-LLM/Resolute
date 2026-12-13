use std::net::{IpAddr, SocketAddr};

use base64::Engine;
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Transport {
    Http,
    Https,
    Ssh,
    Tcp,
}

impl std::fmt::Display for Transport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Http => "Http",
            Self::Https => "Https",
            Self::Ssh => "Ssh",
            Self::Tcp => "Tcp",
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Destination {
    pub host: String,
    pub peer: SocketAddr,
    pub transport: Transport,
    pub ssh: Option<SshDestination>,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SshDestination {
    pub alias: String,
    pub user: Option<String>,
    pub host_key_alias: Option<String>,
}

impl Destination {
    pub fn lease_authority(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.peer.port())
        } else {
            format!("{}:{}", self.host, self.peer.port())
        }
    }

    pub(crate) fn allows_session(&self) -> bool {
        matches!(self.transport, Transport::Http | Transport::Https | Transport::Tcp)
    }

    pub(crate) fn approval_label(&self) -> String {
        if self.same_literal() {
            format!("{} port {}", self.host, self.peer.port())
        } else {
            format!("{} = {}", self.lease_authority(), self.peer)
        }
    }

    fn same_literal(&self) -> bool {
        self.ssh.is_none() && self.host.split('%').next().and_then(|host| host.parse::<IpAddr>().ok())
            .is_some_and(|address| address == self.peer.ip())
    }

    pub(crate) fn question(&self) -> String {
        let link_local = match self.peer.ip().to_canonical() {
            IpAddr::V4(ip) => ip.is_link_local(),
            IpAddr::V6(ip) => ip.is_unicast_link_local(),
        };
        if self.same_literal() {
            let place = if link_local { "a link-local machine" } else { "a machine on your own network" };
            return format!("Connect to {}, {place}?", self.approval_label());
        }
        let network = if link_local { "link-local" } else { "private network" };
        let named = self.ssh.as_ref().map_or_else(|| self.lease_authority(), |ssh| ssh.alias.clone());
        let user = self.ssh.as_ref().and_then(|ssh| ssh.user.as_ref()).map_or_else(String::new, |user| format!(" as user {user}"));
        format!("Connect to {named} = {}{user} on the {network}?", self.peer)
    }

    pub(crate) fn same_authority(&self, host: &str, port: u16) -> bool {
        self.peer.port() == port && (self.host == host || self.host.split_once('%').is_some_and(|(ip, zone)| {
            self.peer.is_ipv6() && (host == ip || host.strip_prefix(ip).and_then(|tail| tail.strip_prefix("%25")) == Some(zone))
        }))
    }

    pub(crate) fn matches(&self, host: &str, port: u16, connect: bool) -> bool {
        self.same_authority(host, port) && connect == (self.transport != Transport::Http)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Lease {
    pub(crate) destination: Destination,
    credential_digest: [u8; 32],
    token: Option<Token>,
    pub(crate) approved_ssh: Option<ApprovedSsh>,
}

#[derive(Clone, Eq, PartialEq)]
struct Token(String);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

#[derive(Clone, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ApprovedSsh {
    pub(crate) argv: Vec<String>,
    pub(crate) git_url: Option<String>,
}

impl std::fmt::Debug for ApprovedSsh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<approved SSH arguments>")
    }
}

impl Lease {
    pub(crate) fn issue(destination: Destination) -> Result<(Self, String), String> {
        let token = crate::mcp::tokens::random_hex_32()?;
        let encoded = base64::engine::general_purpose::STANDARD.encode(format!("resolute:{token}"));
        let credential_digest = Sha256::digest(encoded).into();
        Ok((Self { destination, credential_digest, token: Some(Token(token.clone())), approved_ssh: None }, token))
    }

    pub(crate) fn token(&self) -> Option<&str> {
        self.token.as_ref().map(|token| token.0.as_str())
    }

    pub(crate) fn handover(&self) -> serde_json::Value {
        serde_json::json!({
            "host": self.destination.host,
            "peer": self.destination.peer,
            "transport": match self.destination.transport {
                Transport::Http => "http", Transport::Https => "https",
                Transport::Ssh => "ssh", Transport::Tcp => "tcp",
            },
            "credential_digest": self.credential_digest,
            "ssh": self.destination.ssh,
            "approved_ssh": self.approved_ssh,
        })
    }

    pub(crate) fn from_handover(value: serde_json::Value) -> Option<Self> {
        let transport = match value["transport"].as_str()? {
            "http" => Transport::Http, "https" => Transport::Https,
            "ssh" => Transport::Ssh, "tcp" => Transport::Tcp,
            _ => return None,
        };
        Some(Self {
            destination: Destination {
                host: value["host"].as_str()?.to_owned(),
                peer: value["peer"].as_str()?.parse().ok()?,
                transport,
                ssh: if transport == Transport::Ssh {
                    serde_json::from_value(value["ssh"].clone()).ok()?
                } else {
                    None
                },
            },
            credential_digest: serde_json::from_value(value["credential_digest"].clone()).ok()?,
            token: None,
            approved_ssh: if transport == Transport::Ssh {
                serde_json::from_value(value["approved_ssh"].clone()).ok()?
            } else {
                None
            },
        })
    }

    pub(crate) fn authenticated_token(&self, credential: &str) -> Option<String> {
        if !self.authenticates(credential) {
            return None;
        }
        let (_, value) = credential.split_once(' ')?;
        let decoded = base64::engine::general_purpose::STANDARD.decode(value).ok()?;
        let token = std::str::from_utf8(&decoded).ok()?.strip_prefix("resolute:")?;
        (token.len() == 64
            && token.as_bytes().iter().all(u8::is_ascii_hexdigit)).then(|| token.to_owned())
    }

    pub(crate) fn authenticates(&self, credential: &str) -> bool {
        let Some((scheme, value)) = credential.split_once(' ') else { return false; };
        scheme.eq_ignore_ascii_case("basic") && Sha256::digest(value.as_bytes())[..] == self.credential_digest
    }
}

pub(crate) fn private_peer(ip: IpAddr, local: &[IpAddr]) -> Result<bool, &'static str> {
    let ip = ip.to_canonical();
    if ip.is_loopback() || ip.is_unspecified() || local.iter().any(|address| address.to_canonical() == ip)
        || ["169.254.169.254", "169.254.169.253", "169.254.170.2", "100.100.100.100", "100.100.100.200", "fd00:ec2::254", "fd00:ec2::23", "fd7a:115c:a1e0::53", "fd20:ce::254"].iter().any(|address| address.parse::<IpAddr>() == Ok(ip))
    {
        return Err("Private network approval cannot reach this machine or a cloud metadata endpoint. The operator can name a separate LAN or tailnet machine.");
    }
    Ok(match ip {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local() || ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1]),
        IpAddr::V6(ip) => ip.is_unique_local() || ip.is_unicast_link_local(),
    })
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DestinationError {
    Unavailable(String),
    Unsupported(&'static str),
    DnsNotAllowed(Transport),
    Unresolvable(Transport),
}

impl From<String> for DestinationError {
    fn from(message: String) -> Self {
        Self::Unavailable(message)
    }
}

impl From<&str> for DestinationError {
    fn from(message: &str) -> Self {
        Self::Unavailable(message.into())
    }
}

fn already_permitted(allowlist: &super::egress::Allowlist, host: &str, port: u16) -> bool {
    allowlist.permits(host, port) && allowlist.permits_full_egress(host, port)
}

fn pin_private_peer(host: String, lookup: &str, port: u16, transport: Transport, ssh: Option<SshDestination>, exact_alias: bool, allowlist: &super::egress::Allowlist) -> Result<Option<Destination>, DestinationError> {
    let local = super::local::interface_addresses()
        .map_err(|_| "The operator must restore access to local interface information before approving a private connection.")?;
    let addresses = match lookup.parse::<IpAddr>() {
        Ok(ip) => vec![SocketAddr::new(ip, port)],
        Err(_) => match super::local::resolve_addresses_within(lookup, port, std::time::Duration::from_secs(3)) {
            Ok(addresses) if !addresses.is_empty() => addresses,
            _ if exact_alias || is_private_lookup_name(lookup) => return Err(DestinationError::Unresolvable(transport)),
            _ => return Ok(None),
        },
    };
    Ok(addresses.into_iter().filter(|peer| private_peer(peer.ip(), &local) == Ok(true))
        .min_by_key(|peer| !peer.ip().to_canonical().is_ipv4())
        .filter(|peer| !already_permitted(allowlist, &peer.ip().to_string(), port))
        .map(|peer| Destination { host, peer, transport, ssh }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_lease_handover_retains_authority_and_excludes_the_plaintext_token() {
        let destination = Destination {
            host: "fixture.invalid".into(),
            peer: "192.168.8.3:2222".parse().unwrap(),
            transport: Transport::Ssh,
            ssh: Some(SshDestination {
                alias: "fixture".into(),
                user: Some("operator".into()),
                host_key_alias: Some("pinned-fixture".into()),
            }),
        };
        let (mut lease, token) = Lease::issue(destination.clone()).unwrap();
        lease.approved_ssh = Some(ApprovedSsh {
            argv: vec!["git".into(), "ls-remote".into(), "origin".into()],
            git_url: Some("ssh://operator@fixture.invalid/project.git".into()),
        });
        let wire = lease.handover();
        assert!(!wire.to_string().contains(&token));
        let received = Lease::from_handover(wire).unwrap();
        assert_eq!(received.destination, destination);
        assert_eq!(received.approved_ssh, lease.approved_ssh);
        assert!(received.token().is_none());
        let encoded = base64::engine::general_purpose::STANDARD.encode(format!("resolute:{token}"));
        assert_eq!(received.authenticated_token(&format!("Basic {encoded}")), Some(token));
        assert!(received.authenticated_token("Basic wrong").is_none());
    }

    #[test]
    fn destination_matches_the_approved_authority_and_request_form() {
        let destination = Destination {
            host: "private.example".into(),
            peer: "192.168.9.2:8443".parse().unwrap(),
            transport: Transport::Https,
            ssh: None,
        };
        assert_eq!(destination.lease_authority(), "private.example:8443");
        assert!(destination.matches("private.example", 8443, true));
        assert!(!destination.matches("private.example", 443, true));
        assert!(!destination.matches("192.168.9.2", 8443, true));
        assert!(!destination.matches("private.example", 8443, false));
    }

    #[test]
    fn ipv6_authority_keeps_the_port_outside_the_brackets() {
        let destination = Destination {
            host: "fd00::2".into(),
            peer: "[fd00::2]:22".parse().unwrap(),
            transport: Transport::Ssh,
            ssh: None,
        };
        assert_eq!(destination.lease_authority(), "[fd00::2]:22");
    }
}

pub(crate) fn session_may_lease(layout: &crate::storage::Layout, session: &str) -> bool {
    match crate::agents::origin::of_session(layout, session) {
        Ok(false) => true,
        Ok(true) => crate::daemon::platform_pairing::paired_session(layout, session),
        Err(_) => false,
    }
}

pub(crate) fn operator_ssh_config() -> Result<String, String> {
    use std::io::Read;
    let home = crate::sandbox::protected::operator_home().ok_or("The operator must make the service account home available for SSH alias lookup.")?;
    let path = home.join(".ssh/config");
    let mut file = match crate::storage::atomic::open_regular_file(&path, false) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(_) => return Err("The operator must make the SSH alias configuration readable by the service account.".into()),
    };
    const MAX_CONFIG_BYTES: u64 = 128 * 1024;
    let mut text = String::new();
    file.by_ref().take(MAX_CONFIG_BYTES + 1).read_to_string(&mut text)
        .ok().filter(|size| *size as u64 <= MAX_CONFIG_BYTES)
        .ok_or("The operator must provide a readable SSH configuration under 128 KiB.")?;
    Ok(text)
}

#[cfg(test)]
fn destination_for_call(command: &str, ssh_config: impl FnOnce() -> Result<String, String>) -> Result<Option<Destination>, DestinationError> {
    destination_for_call_in(command, None, &super::egress::Allowlist::from_handover("unconfigured").unwrap(), ssh_config)
}

pub(crate) fn destination_for_call_in(command: &str, cwd: Option<&std::path::Path>, allowlist: &super::egress::Allowlist, ssh_config: impl FnOnce() -> Result<String, String>) -> Result<Option<Destination>, DestinationError> {
    use crate::sandbox::plain_shape::{EgressDestination, Verdict, private_egress_simple_words, recognize_private_egress_shape};

    let Some(words) = private_egress_simple_words(command) else { return Ok(None); };
    let [program, args @ ..] = words.as_slice() else { return Ok(None); };
    if program == "git" && !args.first().is_some_and(|arg| matches!(arg.as_str(), "clone" | "fetch" | "pull" | "push" | "ls-remote")) {
        return Ok(None);
    }
    if program == "rsync" && args.iter().any(|arg| rsync_daemon_operand(arg)) {
        return Err(DestinationError::Unsupported("Rsync daemon mode has no private lease. The operator can use rsync over SSH with a single-colon remote path."));
    }
    if program == "nc" && args.iter().take_while(|arg| arg.starts_with('-') && *arg != "--")
        .any(|arg| arg == "--udp" || !arg.starts_with("--") && arg[1..].contains('u'))
    {
        return Err(DestinationError::Unsupported("Private UDP has no CONNECT route. The operator can use a TCP client if the service supports TCP."));
    }
    let shape = recognize_private_egress_shape(command);
    if shape.verdict != Verdict::Plain || shape.egress != Verdict::Plain || shape.commands.len() != 1 {
        return Ok(None);
    }
    let ssh_host_index = (program == "ssh").then(|| ssh_host_index(args)).flatten();
    let local_args = ssh_host_index.map_or(args, |at| &args[..at]);
    if !local_args.iter().all(|arg| eligible_argument(program, arg)) {
        return Ok(None);
    }
    let git_destination = if program == "git" {
        match cwd {
            Some(cwd) => {
                let Some(remote) = git_remote_url(args, cwd) else { return Ok(None); };
                let Some(endpoint) = git_endpoint(&remote) else { return Ok(None); };
                Some(EgressDestination::Url(endpoint))
            }
            None => None,
        }
    } else {
        None
    };
    let destination = match (git_destination.as_ref(), shape.destinations.as_slice()) {
        (Some(destination), []) | (Some(destination), [_]) | (None, [destination]) => destination,
        _ => return Ok(None),
    };
    let (host, port, transport) = match destination {
        EgressDestination::Url(url) => {
            let Some((scheme, _)) = url.split_once("://") else { return Ok(None); };
            let transport = match (program.as_str(), scheme) {
                ("curl" | "wget", "http") => Transport::Http,
                ("curl" | "wget" | "git", "https") => Transport::Https,
                ("git", "ssh") => Transport::Ssh,
                _ => return Ok(None),
            };
            let Some((host, port)) = url_endpoint(url) else { return Ok(None); };
            (host, port, transport)
        }
        EgressDestination::Authority { value, default_port } => {
            let (host, port) = value.rsplit_once(':')
                .and_then(|(host, port)| port.parse::<u16>().ok().map(|port| (host, port)))
                .unwrap_or((value, *default_port));
            let transport = match program.as_str() {
                "ssh" | "scp" | "sftp" | "rsync" => Transport::Ssh,
                "nc" => Transport::Tcp,
                _ => return Ok(None),
            };
            (host.to_owned(), port, transport)
        }
    };
    let host = canonical_host(host.trim_start_matches('[').trim_end_matches(']'));
    if already_permitted(allowlist, &host, port) { return Ok(None); }
    if transport != Transport::Ssh {
        let alias = if host.parse::<IpAddr>().is_ok() || crate::sandbox::plain_shape::direct_ipv6_host(&host).is_some() {
            None
        } else {
            ssh_config().ok().and_then(|config| super::private_ssh_config::explicit_hostname(&config, &host))
        };
        if alias.is_none() && !may_resolve(&host, port, allowlist) {
            return Err(DestinationError::DnsNotAllowed(transport));
        }
        let lookup = alias.as_deref().unwrap_or(&host);
        return pin_private_peer(host.clone(), lookup, port, transport, None, alias.is_some(), allowlist);
    }

    let url_authority = match destination {
        EgressDestination::Url(url) => url.split_once("://").and_then(|(_, rest)| rest.split(['/', '?', '#']).next()),
        _ => None,
    };
    let url_host = url_authority.map(|authority| authority.rsplit('@').next().unwrap_or(authority));
    let url_port = url_host.and_then(|host| host.rsplit_once(':')).and_then(|(_, port)| port.parse::<u16>().ok());
    let explicit_port = url_port.or_else(|| {
        let port_flag = if program == "ssh" { "-p" } else { "-P" };
        (port != 22 || local_args.iter().any(|arg| arg.starts_with(port_flag))).then_some(port)
    });
    let explicit_user = local_args.iter().enumerate().find_map(|(index, arg)| {
        if program != "ssh" { return None; }
        let tail = arg.strip_prefix("-l")?;
        if tail.is_empty() { local_args.get(index + 1).cloned() } else { Some(tail.into()) }
    }).or_else(|| url_authority.and_then(|authority| authority.rsplit_once('@')).map(|(user, _)| user.to_owned()))
    .or_else(|| {
        let hosts = ssh_host_index.map_or(args, |at| &args[at..at + 1]);
        hosts.iter().find_map(|arg| {
            if matches!(program.as_str(), "scp" | "rsync") && !arg.contains(':') {
                return None;
            }
            let (user, target) = arg.split_once('@')?;
            let target_host = target.split([':', '/']).next()?;
            (target_host.eq_ignore_ascii_case(&host)).then(|| user.rsplit('/').next().unwrap_or(user).to_owned())
        })
    });
    let config = ssh_config()?;
    let (effective, port, ssh) = super::private_ssh_config::expand(&host, explicit_port, explicit_user, &config)?;
    let alias = super::private_ssh_config::explicit_hostname(&config, &host);
    let lookup = if may_resolve(&effective, port, allowlist) {
        &effective
    } else if let Some(configured) = &alias {
        configured
    } else {
        return Err(DestinationError::DnsNotAllowed(transport));
    };
    pin_private_peer(lookup.clone(), lookup, port, transport, Some(ssh), alias.is_some(), allowlist)
}

fn may_resolve(host: &str, port: u16, allowlist: &super::egress::Allowlist) -> bool {
    allowlist.permits_full_egress(host, port) || host.parse::<IpAddr>().is_ok()
        || crate::sandbox::plain_shape::direct_ipv6_host(host).is_some()
        || is_private_lookup_name(host)
}

fn is_private_lookup_name(host: &str) -> bool {
    let name = host.trim_end_matches('.');
    (!name.is_empty() && !name.contains('.'))
        || ["local", "lan", "home.arpa", "internal"].iter().any(|suffix| within_domain(name, suffix))
        || super::outbound::read_text_within(std::path::Path::new("/etc/hosts"), 128 * 1024).is_ok_and(|hosts| hosts.lines().any(|line| {
            let mut fields = line.split('#').next().unwrap_or_default().split_ascii_whitespace();
            fields.next().is_some_and(|ip| ip.parse::<IpAddr>().is_ok())
                && fields.any(|alias| alias.trim_end_matches('.').eq_ignore_ascii_case(name))
        }))
        || super::outbound::read_text_within(std::path::Path::new("/etc/resolv.conf"), 128 * 1024).is_ok_and(|config| resolver_search_matches(name, &config))
}

fn within_domain(name: &str, suffix: &str) -> bool {
    name.strip_suffix(suffix).is_some_and(|prefix| prefix.ends_with('.'))
}

fn resolver_search_matches(name: &str, config: &str) -> bool {
    config.lines().filter_map(|line| {
        let mut words = line.split(['#', ';']).next()?.split_ascii_whitespace();
        matches!(words.next()?, "search" | "domain").then_some(words)
    }).next_back().is_some_and(|mut search| search.any(|domain| {
        let domain = canonical_host(domain.trim_end_matches('.'));
        !domain.is_empty() && domain != "ts.net" && name.strip_suffix(&domain)
            .and_then(|prefix| prefix.strip_suffix('.'))
            .is_some_and(|label| !label.is_empty() && !label.contains('.'))
    }))
}

fn rsync_daemon_operand(arg: &str) -> bool {
    if arg.starts_with("rsync://") {
        return true;
    }
    if let Some((_, tail)) = arg.split_once(']') {
        return tail.starts_with("::");
    }
    arg.split_once(':').is_some_and(|(host, tail)| !host.contains('/') && tail.starts_with(':'))
}

pub(crate) fn canonical_host(host: &str) -> String {
    match host.split_once('%') {
        Some((address, zone)) if address.parse::<std::net::Ipv6Addr>().is_ok() => {
            format!("{}%{zone}", address.to_ascii_lowercase())
        }
        _ => host.to_ascii_lowercase(),
    }
}

fn url_endpoint(url: &str) -> Option<(String, u16)> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?.rsplit('@').next()?;
    if let Some(bracketed) = authority.strip_prefix('[') {
        let (host, tail) = bracketed.split_once(']')?;
        let default = match scheme { "http" => 80, "https" => 443, "ssh" => 22, _ => return None };
        let port = if tail.is_empty() { default } else { tail.strip_prefix(':')?.parse().ok()? };
        let host = host.replacen("%25", "%", 1);
        if port == 0 || crate::sandbox::plain_shape::direct_ipv6_host(&host).is_none() {
            return None;
        }
        return Some((host, port));
    }
    super::injection::reached_by(url).or_else(|| {
        let default = match scheme { "http" => 80, "https" => 443, "ssh" => 22, _ => return None };
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) => (host, port.parse::<u16>().ok()?),
            None => (authority, default),
        };
        (port != 0 && !host.is_empty() && !host.starts_with('-')
            && host.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte)))
            .then(|| (host.to_ascii_lowercase(), port))
    })
}

pub fn git_launch_arguments(mut arguments: Vec<String>, trusted_ssh_command: &str) -> Vec<String> {
    arguments.splice(0..0, ["-c".into(), format!("core.sshCommand={trusted_ssh_command}")]);
    arguments
}

pub(crate) fn git_remote_url(args: &[String], cwd: &std::path::Path) -> Option<String> {
    let (verb, operands) = args.split_first()?;
    let target = operands.iter().find(|arg| !arg.starts_with('-'))?;
    let explicit_url = git_endpoint(target).is_some();
    let resolved = if explicit_url {
        git_lookup_line(cwd, &["ls-remote", "--get-url", "--", target])?
    } else if verb == "clone" || !valid_remote_name(target) || cwd.join(target).exists() {
        return None;
    } else if verb == "push" {
        git_lookup_line(cwd, &["remote", "get-url", "--push", "--all", "--", target])?
    } else {
        git_lookup_line(cwd, &["ls-remote", "--get-url", "--", target])?
    };
    git_endpoint(&resolved).map(|_|resolved)
}

fn valid_remote_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with(['-', '/']) && !name.contains(['/', '\\']) && !name.contains("..")
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"./_-".contains(&byte))
}

fn git_endpoint(value: &str) -> Option<String> {
    if value.contains("://") {
        let parsed = reqwest::Url::parse(value).ok()?;
        return (matches!(parsed.scheme(), "https" | "ssh") && parsed.password().is_none()
            && (parsed.scheme() == "ssh" || parsed.username().is_empty())).then(|| value.to_owned());
    }
    let remote = value.split_once("]:")
        .map(|(host, path)| (&value[..host.len() + 1], path))
        .or_else(|| value.split_once(':'))?;
    let (authority, _) = remote;
    let (user, host) = authority.rsplit_once('@').map_or((None, authority), |(user, host)| (Some(user), host));
    let safe_component = |word: &str| !word.is_empty() && !word.starts_with('-')
        && word.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte));
    if user.is_some_and(|user| !safe_component(user))
        || !safe_component(host) && crate::sandbox::plain_shape::direct_ipv6_host(host).is_none()
    {
        return None;
    }
    Some(format!("ssh://{authority}/"))
}

fn git_lookup_line(cwd: &std::path::Path, arguments: &[&str]) -> Option<String> {
    use crate::sandbox::run::{Confinement, confined_private_git_lookup};

    let mut confinement = Confinement::standard().without_network().in_its_own_tree().with_wall_time(3);
    confinement.evidence = true;
    let output = confined_private_git_lookup(arguments, cwd, confinement).ok()?;
    if output.exit_code != Some(0) {
        return None;
    }
    let answer = std::str::from_utf8(&output.stdout).ok()?.trim_end();
    (!answer.is_empty() && answer.len() <= 4096 && !answer.contains(['\r', '\n'])).then(|| answer.to_owned())
}

fn ssh_host_index(args: &[String]) -> Option<usize> {
    let mut at = 0;
    while let Some(word) = args.get(at) {
        match word.as_str() {
            "--" => return args.get(at + 1).map(|_| at + 1),
            "-p" | "-l" => at += 2,
            _ if word.starts_with('-') => at += 1,
            _ => return Some(at),
        }
    }
    None
}

fn eligible_argument(program: &str, arg: &str) -> bool {
    if !arg.starts_with('-') || arg == "--" || arg == "-" && matches!(program, "curl" | "wget") {
        return true;
    }
    match program {
        "git" => matches!(arg, "-q" | "--quiet" | "-v" | "--verbose" | "--no-tags" | "--single-branch" | "--bare" | "--heads" | "--tags"),
        "curl" => matches!(arg, "--silent" | "--show-error" | "--fail" | "--max-time" | "--head"
            | "--output" | "--request" | "--data" | "--data-binary" | "--header" | "--location" | "--write-out")
            || !arg.starts_with("--") && arg.len() > 1 && arg[1..].bytes().all(|byte| b"sSfImoXdHLw".contains(&byte)),
        "wget" => matches!(arg, "-q" | "-O" | "-T" | "-t" | "-S" | "--quiet" | "--output-document"
            | "--timeout" | "--tries" | "--server-response"),
        "rsync" => matches!(arg, "--archive" | "--verbose" | "--compress" | "--progress" | "--dry-run")
            || !arg.starts_with("--") && arg.len() > 1 && arg[1..].bytes().all(|byte| b"avzrnptog".contains(&byte)),
        "ssh" => matches!(arg, "-q" | "-v" | "-vv" | "-vvv" | "-4" | "-6" | "-T" | "-p" | "-l" | "-N")
            || ["-p", "-l"].iter().any(|option| arg.strip_prefix(option).is_some_and(|tail| !tail.is_empty() && tail.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte)))),
        "scp" | "sftp" => matches!(arg, "-q" | "-v" | "-4" | "-6" | "-r" | "-p" | "-P" | "-C"),
        "nc" => matches!(arg, "-n" | "-v" | "-z" | "-4" | "-6" | "-w"),
        _ => false,
    }
}

#[cfg(test)]
mod reader_tests {
    use super::*;

    #[test]
    fn only_a_private_lookup_failure_is_a_private_refusal() {
        for resolution in [Ok(vec![]), Err(std::io::ErrorKind::NotFound)] {
            crate::security::local::with_interfaces(vec![], || {
                crate::security::local::with_resolution(resolution, || {
                    assert_eq!(destination_for_call("curl https://outside.invalid/", || Ok(String::new())), Ok(None));
                    assert_eq!(destination_for_call("curl https://machine.lan/", || Ok(String::new())),
                        Err(DestinationError::Unresolvable(Transport::Https)));
                    assert_eq!(destination_for_call("curl https://alias.invalid/", || Ok("Host alias.invalid
  HostName outside.invalid".into())),
                        Err(DestinationError::Unresolvable(Transport::Https)));
                })
            });
        }
    }

    #[test]
    fn private_egress_restricted_dns_only_resolves_trusted_names() {
        use crate::security::egress::Allowlist;
        let answer = "192.168.77.8:8080".parse().unwrap();
        let open = Allowlist::from_handover("unconfigured").unwrap();
        let listed = Allowlist::parse(&["listed.outside.invalid:8080".into()]).unwrap();
        let fenced = open.intersect_destinations(&listed);
        crate::security::local::with_interfaces(vec![], || {
            crate::security::local::with_resolution(Ok(vec![answer]), || {
                let read = |host: &str, policy: &Allowlist, config: &str| {
                    destination_for_call_in(&format!("curl http://{host}:8080/"), None, policy, || Ok(config.into()))
                        .map(|destination| destination.map(|destination| destination.peer))
                };
                let count = crate::security::local::TEST_LOOKUP_COUNT.with(std::cell::Cell::get);
                for name in ["random-name.outside.invalid", "node.other-tailnet.ts.net"] {
                    assert_eq!(read(name, &fenced, "Host *
  HostName wildcard.outside.invalid"), Err(DestinationError::DnsNotAllowed(Transport::Http)));
                }
                assert_eq!(crate::security::local::TEST_LOOKUP_COUNT.with(std::cell::Cell::get), count);
                assert_eq!(read("random-name.outside.invalid", &open, ""), Ok(Some(answer)));
                assert!(may_resolve("listed.outside.invalid", 8080, &fenced));
                assert_eq!(read("listed.outside.invalid", &fenced, ""), Ok(None));
                assert_eq!(read("named.outside.invalid", &fenced, "Host named.outside.invalid
  HostName trusted.outside.invalid"), Ok(Some(answer)));
                for host in ["node", "node.local", "node.lan", "node.home.arpa", "node.internal"] {
                    assert_eq!(read(host, &fenced, ""), Ok(Some(answer)), "{host}");
                }
            })
        });
        let resolver = "search owned-tailnet.ts.net local.example
";
        assert!(resolver_search_matches("node.owned-tailnet.ts.net", resolver));
        assert!(resolver_search_matches("node.local.example", resolver));
        assert!(!resolver_search_matches("node.other-tailnet.ts.net", resolver));
        assert!(!resolver_search_matches("node.delegated.local.example", resolver));
        assert!(!resolver_search_matches("node.delegated.owned-tailnet.ts.net", resolver));
        assert!(!resolver_search_matches("node.other-tailnet.ts.net", "search ts.net"));
    }

    #[test]
    fn private_egress_leaves_listed_literals_and_hostnames_to_ordinary_policy() {
        use crate::security::egress::Allowlist;
        let peer = "192.168.2.30:8080".parse().unwrap();
        let policy = Allowlist::parse(&["192.168.2.30:8080".into(), "listed.fixture.lan:8080".into()]).unwrap();
        crate::security::local::with_interfaces(vec![], || {
            crate::security::local::with_resolution(Ok(vec![peer]), || {
                let read = |url| destination_for_call_in(url, None, &policy, || Ok(String::new())).unwrap();
                let before = crate::security::local::TEST_LOOKUP_COUNT.with(std::cell::Cell::get);
                assert_eq!(read("curl http://192.168.2.30:8080/"), None);
                assert_eq!(read("curl http://listed.fixture.lan:8080/"), None);
                assert_eq!(crate::security::local::TEST_LOOKUP_COUNT.with(std::cell::Cell::get), before);
                assert_eq!(read("curl http://unlisted.fixture.lan:8080/"), None);
            })
        });
        let destination = Destination { host: "192.168.2.30".into(), peer, transport: Transport::Http, ssh: None };
        assert_eq!(destination.approval_label(), "192.168.2.30 port 8080");
        assert_eq!(destination.question(), "Connect to 192.168.2.30 port 8080, a machine on your own network?");
    }

    #[test]
    fn private_egress_dual_stack_names_pin_the_first_leasable_ipv4() {
        let v6 = "[fd7a:115c:a1e0::1]:22".parse().unwrap();
        let first = "100.96.1.2:22".parse().unwrap();
        let second = "100.96.1.1:22".parse().unwrap();
        let metadata = "100.100.100.100:22".parse().unwrap();
        let result = crate::security::local::with_interfaces(vec![], || {
            crate::security::local::with_resolution(Ok(vec![v6, metadata, first, second]), || {
                destination_for_call("ssh fileserver uptime", || Ok(String::new()))
            })
        }).unwrap().unwrap();
        assert_eq!(result.peer, first);
        assert!(result.question().contains("fileserver = 100.96.1.2:22"));
    }

    #[test]
    fn private_egress_protected_addresses_leave_the_command_to_ordinary_policy() {
        crate::security::local::with_interfaces(vec!["192.168.2.20".parse().unwrap()], || {
            for host in ["127.0.0.1", "[::1]", "192.168.2.20", "169.254.169.254", "100.100.100.100"] {
                let command = format!("curl http://{host}:8080/");
                assert_eq!(destination_for_call_in(&command, None, &super::super::egress::Allowlist::nothing(), || Ok(String::new())).unwrap(), None, "{command}");
            }
        });
        let allowlist = super::super::egress::Allowlist::parse(&["[::1]:8080".into()]).unwrap();
        assert!(matches!(super::super::bridge::verdict(&allowlist, "CONNECT [::1]:8080 HTTP/1.1"), super::super::bridge::Verdict::Forward(_)));
    }

    #[test]
    fn holder_endpoints_cannot_receive_a_private_lease() {
        let local = ["192.168.2.20".parse().unwrap()];
        for host in ["127.0.0.1", "192.168.2.20", "169.254.169.254", "fd00:ec2::254", "::ffff:127.0.0.1", "100.100.100.100", "100.100.100.200", "169.254.169.253", "fd00:ec2::23", "fd7a:115c:a1e0::53", "fd20:ce::254"] {
            assert!(private_peer(host.parse().unwrap(), &local).is_err(), "{host}");
        }
        for host in ["192.168.2.21", "100.64.0.1", "169.254.20.30", "fd00::2"] {
            assert_eq!(private_peer(host.parse().unwrap(), &local), Ok(true), "{host}");
        }
    }

    #[test]
    fn ssh_alias_pins_the_configured_hostname_port_and_user() {
        let config = "Host other
  HostName 192.168.2.30
  Port 2222
  User ops
";
        let peer = crate::security::local::with_interfaces(vec![], || {
            destination_for_call("ssh other uptime", || Ok(config.into())).unwrap().unwrap()
        });
        assert_eq!(peer.lease_authority(), "192.168.2.30:2222");
        let ssh = peer.ssh.unwrap();
        assert_eq!(ssh.alias, "other");
        assert_eq!(ssh.user.as_deref(), Some("ops"));
    }

    #[test]
    fn supported_clients_pick_the_actual_transport_and_port() {
        for (command, transport, port) in [
            ("curl -sS http://192.168.2.30/", Transport::Http, 80),
            ("wget -q -O - --timeout 5 https://192.168.2.30:8443/pkg", Transport::Https, 8443),
            ("git ls-remote https://192.168.2.30/repo", Transport::Https, 443),
            ("git ls-remote ssh://ops@192.168.2.30:2222/repo", Transport::Ssh, 2222),
            ("ssh -p 2222 ops@192.168.2.30 'uname -a'", Transport::Ssh, 2222),
            ("scp -P 2222 local ops@192.168.2.30:remote", Transport::Ssh, 2222),
            ("sftp -P 2222 ops@192.168.2.30", Transport::Ssh, 2222),
            ("rsync -a local ops@192.168.2.30:remote", Transport::Ssh, 22),
            ("nc -z 192.168.2.30 8080", Transport::Tcp, 8080),
        ] {
            let candidate = crate::security::local::with_interfaces(vec![], || destination_for_call(command, || Ok(String::new())));
            let destination = candidate.unwrap_or_else(|why| panic!("{command}: {why:?}")).unwrap_or_else(|| panic!("{command}: no lease candidate"));
            assert_eq!((destination.transport, destination.peer.port()), (transport, port), "{command}");
        }
    }

    #[test]
    fn an_indirect_ssh_config_cannot_select_an_approved_destination() {
        for setting in ["ProxyCommand helper", "ProxyJump other", "LocalCommand helper", "Include elsewhere"] {
            let config = format!("Host other\n  HostName 192.168.2.30\n  {setting}");
            assert!(matches!(destination_for_call("ssh other uptime", || Ok(config)), Err(DestinationError::Unavailable(_))), "{setting}");
        }
    }

    #[test]
    fn scoped_ipv6_keeps_its_interface_and_tailnet_names_show_the_peer() {
        let scoped: SocketAddr = "[fe80::12%7]:8080".parse().unwrap();
        let result = crate::security::local::with_interfaces(vec![], || {
            crate::security::local::with_resolution(Ok(vec![scoped]), || {
                destination_for_call("nc -z fe80::12%7 8080", || Ok(String::new()))
            })
        }).unwrap().unwrap();
        assert_eq!(result.peer, scoped);
        assert_eq!(result.lease_authority(), "[fe80::12%7]:8080");
        assert!(result.question().contains("link-local"));
        assert!(result.same_authority("fe80::12", 8080));
        assert!(!result.same_authority("fe80::12%8", 8080));

        let tailnet = crate::security::local::with_interfaces(vec![], || {
            crate::security::local::with_resolution(Ok(vec!["100.96.1.2:443".parse().unwrap()]), || {
                destination_for_call("curl https://node.tail.example/", || Ok(String::new()))
            })
        }).unwrap().unwrap();
        assert!(tailnet.question().contains("node.tail.example:443 = 100.96.1.2:443"));
    }

    #[test]
    fn udp_and_rsync_daemon_modes_get_explicit_refusals() {
        for command in ["nc -uz 192.168.2.30 22", "rsync local 192.168.2.30::module", "rsync local rsync://192.168.2.30/module"] {
            assert!(matches!(destination_for_call(command, || Ok(String::new())), Err(DestinationError::Unsupported(_))), "{command}");
        }
    }

    #[test]
    fn git_remote_names_use_gits_effective_fetch_and_push_urls() {
        let root = crate::storage::scratch::root();
        if !std::path::Path::new("/usr/bin/git").is_file() || crate::enforcement::free_bytes(&root) < crate::enforcement::SCRATCH_FLOOR + 64 * 1024 {
            crate::enforcement::stood_down("private Git remote lookup", Some("system Git or fixture disk space is unavailable"), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        let repo = root.join(format!("private-git-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("/usr/bin/git").args(args).current_dir(&repo)
                .env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null")
                .status().unwrap().success()
        };
        assert!(git(&["init", "--quiet"]));
        assert!(git(&["config", "remote.origin.url", "https://192.168.2.30/read"]));
        assert!(git(&["config", "remote.origin.pushurl", "ops@192.168.2.31:write"]));
        let destination = |command| crate::security::local::with_interfaces(vec![], || {
            destination_for_call_in(command, Some(&repo), &super::super::egress::Allowlist::nothing(), || Ok(String::new()))
        });
        let fetch = destination("git fetch origin");
        let push = destination("git push origin");
        let missing = destination("git fetch missing");
        std::fs::remove_dir_all(repo).unwrap();
        assert_eq!(fetch.unwrap().unwrap().peer, "192.168.2.30:443".parse().unwrap());
        let push = push.unwrap().unwrap();
        assert_eq!(push.peer, "192.168.2.31:22".parse().unwrap());
        assert_eq!(push.ssh.unwrap().user.as_deref(), Some("ops"));
        assert_eq!(missing.unwrap(), None);
    }

    #[test]
    fn only_the_bare_plain_client_can_request_a_private_lease() {
        for command in [
            "ssh -o StrictHostKeyChecking=no 192.168.2.30",
            "ssh -L 1234:localhost:22 192.168.2.30",
            "ssh -F /dev/null 192.168.2.30",
            "PATH=./bin ssh 192.168.2.30",
            "./ssh 192.168.2.30",
            "ssh 192.168.2.30 &",
            "rsync -e ssh file 192.168.2.30:dst",
        ] {
            assert_eq!(destination_for_call(command, || panic!("SSH config read for {command}")), Ok(None), "{command}");
        }
    }
}
