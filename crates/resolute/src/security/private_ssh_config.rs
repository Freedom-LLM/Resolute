use super::private_egress::SshDestination;

const INDIRECT: &str = "The operator's SSH configuration uses an indirection Resolute does not follow. The operator can name the concrete destination or use a plain Host entry.";

pub(super) fn expand(alias: &str, explicit_port: Option<u16>, explicit_user: Option<String>, config: &str) -> Result<(String, u16, SshDestination), &'static str> {
    let mut selected = true;
    let mut host = None;
    let mut port = explicit_port;
    let mut user = explicit_user.as_deref().map(plain).transpose()?.map(str::to_owned);
    let mut host_key_alias = None;
    for line in config.lines() {
        let line = line.trim_start();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((keyword, rest)) = line.split_once(|c: char| c.is_ascii_whitespace() || c == '=') else {
            return Err(INDIRECT);
        };
        let value = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '=').trim();
        let keyword = keyword.to_ascii_lowercase();
        if keyword == "match" {
            return Err(INDIRECT);
        }
        if keyword == "host" {
            selected = matches_host(value, alias)?;
            continue;
        }
        if !selected {
            continue;
        }
        match keyword.as_str() {
            "proxycommand" | "proxyjump" | "include" | "localcommand" | "canonicalizehostname" => return Err(INDIRECT),
            "hostname" if host.is_none() => host = Some(super::private_egress::canonical_host(plain(value)?)),
            "port" if port.is_none() => port = Some(value.parse().ok().filter(|&port| port > 0).ok_or(INDIRECT)?),
            "user" if user.is_none() => user = Some(plain(value)?.to_owned()),
            "hostkeyalias" if host_key_alias.is_none() => host_key_alias = Some(plain(value)?.to_owned()),
            _ => {}
        }
    }
    let destination = SshDestination { alias: alias.into(), user, host_key_alias };
    Ok((host.unwrap_or_else(|| alias.to_owned()), port.unwrap_or(22), destination))
}

pub(super) fn explicit_hostname(config: &str, host: &str) -> Option<String> {
    let mut exact = false;
    for line in config.lines() {
        let line = line.split('#').next()?.trim();
        let Some((keyword, value)) = line.split_once(|ch: char| ch.is_ascii_whitespace() || ch == '=') else { continue; };
        let value = value.trim_start_matches(|ch: char| ch.is_ascii_whitespace() || ch == '=');
        if keyword.eq_ignore_ascii_case("match") {
            exact = false;
        } else if keyword.eq_ignore_ascii_case("host") {
            exact = value.split_ascii_whitespace().any(|alias| alias.eq_ignore_ascii_case(host))
                && matches_host(value, host).ok() == Some(true);
        } else if exact && keyword.eq_ignore_ascii_case("hostname") {
            return plain(value).ok().map(super::private_egress::canonical_host);
        }
    }
    None
}

fn plain(value: &str) -> Result<&str, &'static str> {
    if !value.is_empty() && !value.starts_with('-')
        && (value.parse::<std::net::IpAddr>().is_ok() || crate::sandbox::plain_shape::direct_ipv6_host(value).is_some() || value.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)))
    {
        Ok(value)
    } else {
        Err(INDIRECT)
    }
}

fn matches_host(patterns: &str, alias: &str) -> Result<bool, &'static str> {
    let mut included = false;
    for pattern in patterns.split_ascii_whitespace().take_while(|pattern| !pattern.starts_with('#')) {
        let (negated, pattern) = pattern.strip_prefix('!').map_or((false, pattern), |pattern| (true, pattern));
        if pattern.is_empty() || !pattern.bytes().all(|c| c.is_ascii_alphanumeric() || b".-_?*".contains(&c)) {
            return Err(INDIRECT);
        }
        if crate::sandbox::manifest::glob_match(&pattern.to_ascii_lowercase(), alias) {
            if negated {
                return Ok(false);
            }
            included = true;
        }
    }
    Ok(included)
}
