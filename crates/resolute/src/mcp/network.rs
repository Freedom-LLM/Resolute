use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use super::provider::Settings;
use super::admission::MANUAL;

#[derive(Clone)]
pub(crate) struct TransportPolicy {
    pub(crate) encryption: Option<std::sync::Arc<rustls::ServerConfig>>,
    pub(crate) plain: bool,
}

pub(crate) fn transport(settings: &Settings) -> Result<TransportPolicy, String> {
    let encryption = match (settings.certificate_file.as_os_str().is_empty(), settings.identity_file.as_os_str().is_empty()) {
        (true, true) => None,
        (false, false) => Some(super::wire::configuration(&settings.certificate_file, &settings.identity_file)?),
        _ => return Err(format!("MCP encryption needs both certificate_file and identity_file. {MANUAL}")),
    };
    if settings.network_enabled && encryption.is_none() && !settings.allow_plain {
        return Err(format!("The MCP network door needs an encryption certificate and identity, or the owner's explicit plain-connection consent. {MANUAL}"));
    }
    Ok(TransportPolicy { encryption, plain: !settings.network_enabled || settings.allow_plain })
}


pub(crate) fn private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1]),
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() { Some(ip) => private(IpAddr::V4(ip)), None => ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local() },
    }
}

pub(crate) fn range(raw: &str) -> Result<(IpAddr, IpAddr), String> {
    let (ip, prefix) = raw.split_once('/').ok_or_else(|| format!("A trusted range needs an address and prefix length. {MANUAL}"))?;
    let ip: IpAddr = ip.parse().map_err(|_| format!("A trusted range needs a numeric IP address. {MANUAL}"))?;
    let prefix: u32 = prefix.parse().map_err(|_| format!("A trusted range needs a numeric prefix length. {MANUAL}"))?;
    let mask = match ip {
        IpAddr::V4(_) if (1..=32).contains(&prefix) => IpAddr::V4(Ipv4Addr::from(u32::MAX << (32 - prefix))),
        IpAddr::V6(_) if (1..=128).contains(&prefix) => IpAddr::V6(Ipv6Addr::from(u128::MAX << (128 - prefix))),
        _ => return Err(format!("The trusted range prefix must be 1-32 for IPv4 or 1-128 for IPv6. {MANUAL}")),
    };
    if !private(ip) { return Err(format!("Public internet addresses cannot be trusted for MCP. {MANUAL}")); }
    Ok((ip, mask))
}

pub(crate) fn interfaces(settings: &Settings) -> Result<Vec<(IpAddr, IpAddr)>, String> {
    let mut found = crate::daemon::home_network::the_boxs_own_subnets();
    let mut first: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: the interface list and sockaddr pointers are read before being freed exactly once.
    unsafe {
        if libc::getifaddrs(&mut first) != 0 { return Err(format!("MCP cannot read this machine's interfaces. {MANUAL}")); }
        let mut at = first;
        while !at.is_null() {
            let entry = &*at;
            if !entry.ifa_name.is_null() && settings.trusted_interfaces.iter().any(|name| name == std::ffi::CStr::from_ptr(entry.ifa_name).to_string_lossy().as_ref()) {
                let decode = |pointer: *const libc::sockaddr| -> Option<IpAddr> {
                    if pointer.is_null() { return None; }
                    match i32::from((*pointer).sa_family) {
                        libc::AF_INET => Some(IpAddr::V4(Ipv4Addr::from(u32::from_be((*(pointer as *const libc::sockaddr_in)).sin_addr.s_addr)))),
                        libc::AF_INET6 => Some(IpAddr::V6(Ipv6Addr::from((*(pointer as *const libc::sockaddr_in6)).sin6_addr.s6_addr))),
                        _ => None,
                    }
                };
                if let (Some(address), Some(mask)) = (decode(entry.ifa_addr), decode(entry.ifa_netmask)) { found.push((address, mask)); }
            }
            at = entry.ifa_next;
        }
        libc::freeifaddrs(first);
    }
    Ok(bindable_addresses(found))
}

fn bindable_addresses(mut found: Vec<(IpAddr, IpAddr)>) -> Vec<(IpAddr, IpAddr)> {
    found.retain(|(ip, _)| private(*ip) && !ip.is_loopback() && !matches!(ip, IpAddr::V6(ip) if ip.is_unicast_link_local()));
    found.sort(); found.dedup();
    found
}

pub(crate) fn permits(settings: &Settings, local: IpAddr, peer: IpAddr) -> Result<(), String> {
    permits_on(settings, local, peer, &interfaces(settings)?)
}

fn permits_on(settings: &Settings, local: IpAddr, peer: IpAddr, interfaces: &[(IpAddr, IpAddr)]) -> Result<(), String> {
    trusted_source_on(settings, local, peer, interfaces)
}

fn trusted_source_on(settings: &Settings, local: IpAddr, peer: IpAddr, interfaces: &[(IpAddr, IpAddr)]) -> Result<(), String> {
    if peer.is_loopback() && local.is_loopback() { return Ok(()); }
    if !settings.network_enabled { return Err(format!("MCP network access is switched off. {MANUAL}")); }
    if !private(peer) { return Err(format!("MCP refuses public internet source addresses. {MANUAL}")); }
    if !interfaces.iter().any(|(ip, _)| *ip == local) { return Err(format!("MCP does not listen on this interface. {MANUAL}")); }
    if interfaces.iter().any(|(address, mask)| crate::daemon::home_network::same_subnet(peer, *address, *mask)) || settings.trusted_ranges.iter().filter_map(|raw| range(raw).ok()).any(|(address, mask)| crate::daemon::home_network::same_subnet(peer, address, mask)) { return Ok(()); }
    Err(format!("This source is outside the trusted MCP networks. {MANUAL}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fake_interface_inventory_preserves_usable_addresses_and_drops_link_local() {
        let addresses = bindable_addresses(vec![("fe80::1".parse().unwrap(), "ffff:ffff:ffff:ffff::".parse().unwrap()), ("fd12::1".parse().unwrap(), "ffff:ffff:ffff:ffff::".parse().unwrap()), ("100.64.1.2".parse().unwrap(), "255.255.255.255".parse().unwrap())]);
        assert_eq!(addresses.len(), 2);
        assert!(addresses.iter().all(|(ip, _)| !matches!(ip, IpAddr::V6(ip) if ip.is_unicast_link_local())));
    }

    #[test]
    fn a_named_tunnel_never_returns_an_unscoped_link_local_bind_address() {
        let settings = Settings { trusted_interfaces: vec!["tailscale0".into()], ..Settings::default() };
        let addresses = interfaces(&settings).unwrap();
        assert!(addresses.iter().all(|(ip, _)| !matches!(ip, IpAddr::V6(ip) if ip.is_unicast_link_local())), "a named tunnel returned a link-local IPv6 address without its interface scope");
    }

    #[test]
    fn fake_home_and_vpn_sources_follow_only_the_owners_trusted_networks() {
        let interfaces = [("192.168.1.2".parse().unwrap(), "255.255.255.0".parse().unwrap()), ("10.20.0.2".parse().unwrap(), "255.255.255.0".parse().unwrap())];
        let local = "10.20.0.2".parse().unwrap();
        let mut settings = Settings { network_enabled: true, ..Settings::default() };
        assert!(trusted_source_on(&settings, "192.168.1.2".parse().unwrap(), "192.168.1.8".parse().unwrap(), &interfaces).is_ok());
        assert!(trusted_source_on(&settings, local, "10.20.0.8".parse().unwrap(), &interfaces).is_ok());
        let remote = "172.20.0.8".parse().unwrap();
        assert!(trusted_source_on(&settings, local, remote, &interfaces).is_err());
        settings.trusted_ranges.push("172.20.0.0/16".into());
        assert!(trusted_source_on(&settings, local, remote, &interfaces).is_ok());
        assert!(trusted_source_on(&settings, "10.99.0.2".parse().unwrap(), remote, &interfaces).is_err());
        settings.network_enabled = false;
        assert!(trusted_source_on(&settings, local, remote, &interfaces).is_err());
    }

    #[test]
    fn public_sources_stay_refused_even_inside_an_owner_added_range() {
        let mut settings = Settings { network_enabled: true, ..Settings::default() };
        settings.trusted_ranges.push("8.0.0.0/8".into());
        assert!(permits(&settings, "192.168.1.2".parse().unwrap(), "8.8.8.8".parse().unwrap()).is_err());
        assert!(range("8.8.8.0/24").is_err());
        assert!(range("0.0.0.0/0").is_err());
        assert!(!private("::ffff:8.8.8.8".parse().unwrap()));
        for ip in ["192.168.1.8", "10.1.1.8", "172.16.1.8", "100.64.1.8", "fd00::8"] { assert!(private(ip.parse().unwrap())); }
    }

    #[test]
    fn switched_off_network_access_refuses_private_peers() {
        assert!(permits(&Settings::default(), "192.168.1.2".parse().unwrap(), "192.168.1.8".parse().unwrap()).is_err());
        assert!(permits(&Settings::default(), "127.0.0.1".parse().unwrap(), "127.0.0.1".parse().unwrap()).is_ok());
    }
}
