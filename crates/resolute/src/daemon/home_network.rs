#[cfg(test)]
#[path = "../../tests/common/enforcement.rs"]
mod enforcement;
use std::net::IpAddr;

pub const AWAY_FROM_HOME: &str = "This is done only on the machine Resolute runs on or from its home \
     network, and this request came from elsewhere. Do it at home, or on the machine itself.";

pub const A_FORWARDING_HEADER_IS_AWAY: &str = "This is done only on the machine Resolute runs on or from its home \
     network, and this request carried a forwarding header (X-Forwarded-For, Forwarded, Via and the like), so it is \
     treated as one from away wherever the browser is. Open the dashboard at the address `resolute dashboard` prints \
     rather than through the proxy, or approve, raise and lift on the machine itself with `resolute devices`. The \
     manual explains this under \"The web dashboard\".";

pub const A_LOOPBACK_NAME_FROM_THE_NETWORK_IS_AWAY: &str = "This is done only on the machine Resolute runs on or from \
     its home network, and this request came from another address on the network while naming the dashboard by a \
     loopback address, which is how a proxy or tunnel that adds no forwarding header looks, so it is treated as one \
     from away. Open the dashboard at the address `resolute dashboard` prints, or approve, raise and lift on the \
     machine itself with `resolute devices`. If a proxy or tunnel carries other browsers here, set \
     `dashboard.behind_a_proxy = true`. The manual explains this under \"The web dashboard\".";

pub const A_DECLARED_PROXY_IS_AWAY: &str = "This is done only on the machine Resolute runs on or from its home \
     network, and `dashboard.behind_a_proxy` is set, so every page is treated as one from away and no page can ask \
     to pair while it is set. Approve, raise and lift on the machine itself with `resolute devices`. The manual \
     explains this under \"The web dashboard\".";

pub const TUNNELS: &[&str] = &[
    "tailscale", "wg", "tun", "zt", "utun", "docker", "br-", "virbr", "veth", "lxc", "lxd", "cni", "podman",
    "flannel", "cali", "vnet", "tap", "resolute",
];

pub fn an_interface_home_can_be_on(name: &str, point_to_point: bool) -> bool {
    !point_to_point && !TUNNELS.iter().any(|tunnel| name.starts_with(tunnel))
}

pub const IPV6_ADDRESS_TABLE: &str = "/proc/net/if_inet6";

const IFA_F_TEMPORARY: u32 = 0x01;
const IFA_F_DEPRECATED: u32 = 0x20;

pub fn passing_ipv6_addresses(table: &str) -> Vec<IpAddr> {
    table
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let flags = u32::from_str_radix(fields.get(4)?, 16).ok()?;
            let raw = u128::from_str_radix(fields.first()?, 16).ok().filter(|_| fields[0].len() == 32)?;
            (flags & (IFA_F_TEMPORARY | IFA_F_DEPRECATED) != 0).then(|| IpAddr::V6(std::net::Ipv6Addr::from(raw)))
        })
        .collect()
}

pub fn in_a_tailnet(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            a == 100 && (64..128).contains(&b)
        }
        IpAddr::V6(v6) => {
            let segments = v6.segments();
            segments[0] == 0xfd7a && segments[1] == 0x115c && segments[2] == 0xa1e0
        }
    }
}

pub fn same_subnet(peer: IpAddr, address: IpAddr, mask: IpAddr) -> bool {
    match (peer, address, mask) {
        (IpAddr::V4(peer), IpAddr::V4(address), IpAddr::V4(mask)) => {
            let mask = u32::from(mask);
            mask != 0 && u32::from(peer) & mask == u32::from(address) & mask
        }
        (IpAddr::V6(peer), IpAddr::V6(address), IpAddr::V6(mask)) => {
            let mask = u128::from(mask);
            mask != 0 && u128::from(peer) & mask == u128::from(address) & mask
        }
        _ => false,
    }
}

fn an_address(raw: *const libc::sockaddr) -> Option<IpAddr> {
    if raw.is_null() {
        return None;
    }
    // SAFETY: getifaddrs hands back sockaddr pointers that are valid until freeifaddrs, and the
    // family field says which concrete type each one points at.
    unsafe {
        match i32::from((*raw).sa_family) {
            libc::AF_INET => {
                let held = &*(raw as *const libc::sockaddr_in);
                Some(IpAddr::from(u32::from_be(held.sin_addr.s_addr).to_be_bytes()))
            }
            libc::AF_INET6 => {
                let held = &*(raw as *const libc::sockaddr_in6);
                Some(IpAddr::from(held.sin6_addr.s6_addr))
            }
            _ => None,
        }
    }
}

pub fn the_boxs_own_subnets() -> Vec<(IpAddr, IpAddr)> {
    let mut found = Vec::new();
    let mut first: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `first` with a list this function walks read-only and frees once.
    unsafe {
        if libc::getifaddrs(&mut first) != 0 {
            return found;
        }
        let mut at = first;
        while !at.is_null() {
            let entry = &*at;
            let name = if entry.ifa_name.is_null() {
                String::new()
            } else {
                std::ffi::CStr::from_ptr(entry.ifa_name).to_string_lossy().to_string()
            };
            let a_tunnel = !an_interface_home_can_be_on(&name, entry.ifa_flags & (libc::IFF_POINTOPOINT as libc::c_uint) != 0);
            if let (Some(address), Some(mask)) = (an_address(entry.ifa_addr), an_address(entry.ifa_netmask))
                && !address.is_loopback()
                && !matches!(address, IpAddr::V6(ip) if ip.is_unicast_link_local())
                && !in_a_tailnet(address)
                && !a_tunnel
            {
                found.push((address, mask));
            }
            at = entry.ifa_next;
        }
        libc::freeifaddrs(first);
    }
    found
}

pub fn a_subnet_home_can_be(address: IpAddr) -> bool {
    match address.to_canonical() {
        IpAddr::V4(address) => address.is_private(),
        IpAddr::V6(address) => address.segments()[0] & 0xfe00 == 0xfc00,
    }
}

pub fn is_home(peer: IpAddr, subnets: &[(IpAddr, IpAddr)]) -> bool {
    let peer = peer.to_canonical();
    if peer.is_loopback() {
        return true;
    }
    if in_a_tailnet(peer) || matches!(peer, IpAddr::V6(ip) if ip.is_unicast_link_local()) || !a_subnet_home_can_be(peer) {
        return false;
    }
    subnets.iter().filter(|(address, _)| a_subnet_home_can_be(*address)).any(|(address, mask)| same_subnet(peer, *address, *mask))
}

pub fn this_peer_is_home(peer: IpAddr) -> bool {
    is_home(peer, &the_boxs_own_subnets())
}

pub fn tunnel_addresses() -> Vec<(IpAddr,IpAddr)> {
    let mut first: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs returns a list kept alive until its single freeifaddrs call.
    unsafe {
        if libc::getifaddrs(&mut first)!=0{return Vec::new();}
        let mut at=first;let mut found=Vec::new();
        while !at.is_null(){let entry=&*at;
            if !entry.ifa_name.is_null(){let name=std::ffi::CStr::from_ptr(entry.ifa_name).to_string_lossy();
                if ["tailscale","wg","zt"].iter().any(|prefix|name.starts_with(prefix))
                    && let (Some(address),Some(mask))=(an_address(entry.ifa_addr),an_address(entry.ifa_netmask)){found.push((address,mask));}
            }
            at=entry.ifa_next;
        }
        libc::freeifaddrs(first);found
    }
}

pub fn tunnel_peer_is_permitted(local: IpAddr, peer: IpAddr) -> bool {
    tunnel_addresses().iter().any(|(address,mask)|*address==local&&((in_a_tailnet(local)&&in_a_tailnet(peer))||same_subnet(peer,*address,*mask)))
}


#[cfg(test)]
mod tests {
    use super::*;


    #[test]
    fn a_reachable_link_local_bridge_peer_is_not_home() {
        let started=std::time::Instant::now();
        let mut first: *mut libc::ifaddrs=std::ptr::null_mut();
        let mut bridge=None;let mut lan_link_local=false;
        // SAFETY: the list is read while getifaddrs owns it and freed once below.
        unsafe {
            assert_eq!(libc::getifaddrs(&mut first),0);
            let mut at=first;
            while !at.is_null() {let entry=&*at;
                if !entry.ifa_name.is_null() && !entry.ifa_addr.is_null() && i32::from((*entry.ifa_addr).sa_family)==libc::AF_INET6 {
                    let name=std::ffi::CStr::from_ptr(entry.ifa_name).to_string_lossy();
                    let addr=&*(entry.ifa_addr as *const libc::sockaddr_in6);
                    let ip=std::net::Ipv6Addr::from(addr.sin6_addr.s6_addr);
                    if (name.starts_with("docker") || name.starts_with("br-")) && ip.is_unicast_link_local() {bridge=Some((ip,libc::if_nametoindex(entry.ifa_name)));}
                    if an_interface_home_can_be_on(&name,entry.ifa_flags & libc::IFF_POINTOPOINT as u32 != 0) && ip.is_unicast_link_local() {lan_link_local=true;}
                }at=entry.ifa_next;
            }
            libc::freeifaddrs(first);
        }
        let Some((ip,scope))=bridge else {
            enforcement::stood_down("reachable IPv6 bridge peer",Some("this host has no bridge link-local address"),"cargo test --lib a_reachable_link_local_bridge_peer_is_not_home -- --nocapture on a host with a bridge and LAN link-local address");return;
        };
        if !lan_link_local {
            enforcement::stood_down("IPv6 bridge and LAN scope control",Some("no eligible LAN link-local address is recorded"),"cargo test --lib a_reachable_link_local_bridge_peer_is_not_home -- --nocapture on a host with a bridge and LAN link-local address");return;
        }
        let listener=std::net::TcpListener::bind(("::",0)).unwrap();
        let client=std::net::TcpStream::connect_timeout(&std::net::SocketAddr::V6(std::net::SocketAddrV6::new(ip,listener.local_addr().unwrap().port(),0,scope)),std::time::Duration::from_secs(2)).unwrap();
        let (server,peer)=listener.accept().unwrap();let home=this_peer_is_home(peer.ip());drop(server);drop(client);
        eprintln!("wildcard IPv6 listener received bridge peer {peer}, scope={scope}, home={home}, measured in {} microseconds", started.elapsed().as_micros());
        assert!(!home,"a reachable peer on an excluded bridge matched an unrelated LAN link-local subnet");
    }

    #[test]
    fn a_link_local_peer_on_another_link_is_never_home() {
        let mask="ffff:ffff:ffff:ffff::".parse().unwrap();
        let lan=[("fe80::1234".parse().unwrap(),mask)];
        for peer in ["fe80::5678", "febf::1"] {
            assert!(!is_home(peer.parse().unwrap(), &lan), "scope-free link-local peer {peer} was home");
        }
        assert!(same_subnet("fe80::5678".parse().unwrap(),lan[0].0,mask),"the generic subnet helper still serves tunnel routing");
        assert!(is_home("fd00:1234::2".parse().unwrap(), &[("fd00:1234::1".parse().unwrap(),mask)]));
        assert!(is_home("::1".parse().unwrap(), &lan));
    }

    #[test]
    fn a_bridge_or_a_tunnel_is_never_home() {
        for away in ["docker0", "br-0123456789ab", "virbr0", "veth12", "wg0", "tailscale0", "tun0"] {
            assert!(!an_interface_home_can_be_on(away, false), "{away}");
        }
        assert!(!an_interface_home_can_be_on("eth0", true), "a point-to-point link was taken for home");
        assert!(an_interface_home_can_be_on("enp3s0", false), "the control: the box's own network card is home");
    }

    #[test]
    fn an_openvpn_tap_interface_is_never_home() {
        for away in ["tap0", "tap-vpn"] {
            assert!(!an_interface_home_can_be_on(away, false), "a peer on the OpenVPN TAP interface {away} was taken for home");
        }
        assert!(an_interface_home_can_be_on("eth0", false), "the control: the box's own network card is home");
    }

    #[test]
    fn a_public_subnet_the_box_sits_on_is_not_home() {
        let mask24: IpAddr = "255.255.255.0".parse().unwrap();
        let mask64: IpAddr = "ffff:ffff:ffff:ffff::".parse().unwrap();
        for (box_address, mask, neighbor) in [("203.0.113.10", mask24, "203.0.113.77"), ("8.8.4.10", mask24, "8.8.4.77"), ("2001:db8:1::10", mask64, "2001:db8:1::77")] {
            assert!(!is_home(neighbor.parse().unwrap(), &[(box_address.parse().unwrap(), mask)]), "a neighbor on a public subnet the box sits on (a VPS, a cloud network) was taken for home: {neighbor}");
        }
        for (box_address, mask, neighbor) in [("192.168.1.10", mask24, "192.168.1.77"), ("172.20.0.10", mask24, "172.20.0.77"), ("10.4.0.10", mask24, "10.4.0.77"), ("fd12:3456::10", mask64, "fd12:3456::77")] {
            assert!(is_home(neighbor.parse().unwrap(), &[(box_address.parse().unwrap(), mask)]), "the control failed: a neighbor on a private subnet the box sits on is not home: {neighbor}");
        }
        assert!(is_home("127.0.0.1".parse().unwrap(), &[("203.0.113.10".parse().unwrap(), mask24)]), "the control failed: this machine stopped being home on a public subnet");
    }

    #[test]
    fn a_public_peer_inside_a_wide_mask_on_a_private_subnet_is_not_home() {
        let wide = |bits: u32| IpAddr::V4(std::net::Ipv4Addr::from(u32::MAX.checked_shl(32 - bits).unwrap_or(0)));
        let mask_v6_6: IpAddr = "fc00::".parse().unwrap();
        for (box_address, mask, peer) in [("192.168.1.5", wide(8), "192.0.2.7"), ("192.168.1.5", wide(8), "192.1.2.3"), ("10.1.2.3", wide(1), "8.8.8.8"), ("172.31.255.5", wide(11), "172.1.0.9"), ("fd00::5", mask_v6_6, "fec0::9"), ("192.168.1.5", wide(8), "::ffff:192.0.2.7")] {
            let subnet = [(box_address.parse().unwrap(), mask)];
            assert!(same_subnet(peer.parse::<IpAddr>().unwrap().to_canonical(), subnet[0].0, mask), "the control failed: {peer} is not inside {box_address}'s mask, so this row measures nothing");
            assert!(!is_home(peer.parse().unwrap(), &subnet), "a public peer inside the mask of a private subnet the box sits on was taken for home: box {box_address}, peer {peer}");
        }
        assert!(is_home("192.168.200.9".parse().unwrap(), &[("192.168.1.5".parse().unwrap(), wide(8))]), "the control failed: a private peer inside the wide mask is not home");
    }

    #[test]
    fn home_is_the_box_or_a_network_it_sits_on_and_never_a_tailnet() {
        let lan = [("10.0.0.10".parse().unwrap(), "255.255.255.0".parse().unwrap())];
        assert!(is_home("127.0.0.1".parse().unwrap(), &lan));
        assert!(is_home("::1".parse().unwrap(), &lan));
        assert!(is_home("10.0.0.77".parse().unwrap(), &lan), "the control: a neighbor on the LAN is home");
        assert!(is_home("::ffff:10.0.0.77".parse().unwrap(), &lan), "a LAN neighbor reaching a dual-stack listener as a mapped address was not home");
        assert!(!is_home("10.0.1.77".parse().unwrap(), &lan), "another subnet was taken for home");
        let on_a_tailnet = [("100.101.0.1".parse().unwrap(), "255.192.0.0".parse().unwrap())];
        assert!(!is_home("100.101.102.103".parse().unwrap(), &on_a_tailnet), "a tailnet peer was taken for home because the box is on the tailnet too");
        assert!(!is_home("8.8.8.8".parse().unwrap(), &lan));
        assert!(!is_home("10.0.0.77".parse().unwrap(), &[]), "with no subnet of its own, a LAN peer was home");
    }

    #[test]
    fn a_temporary_or_deprecated_ipv6_address_is_passing_and_a_stable_one_is_not() {
        let table = "20010db8000000000000000000000010 02 40 00 00 eth0\n\
                     20010db800000000000000000000aaaa 02 40 00 01 eth0\n\
                     20010db800000000000000000000dddd 02 40 00 20 eth0\n\
                     20010db800000000000000000000eeee 02 40 00 80 eth0\n\
                     fe80000000000000021122fffe334455 03 40 20 80 eth0\n\
                     short 02 40 00 01 eth0\n";
        let passing = passing_ipv6_addresses(table);
        let ip = |text: &str| text.parse::<IpAddr>().unwrap();
        assert_eq!(passing, vec![ip("2001:db8::aaaa"), ip("2001:db8::dddd")], "temporary and deprecated addresses were not told apart from stable ones");
        assert!(!passing.contains(&ip("2001:db8::10")) && !passing.contains(&ip("2001:db8::eeee")), "the control: a stable or permanent address is not passing");
    }
}
