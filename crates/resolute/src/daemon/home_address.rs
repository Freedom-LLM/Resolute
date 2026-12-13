use std::net::IpAddr;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub interface: String,
    pub address: IpAddr,
}

pub const ROUTE_TABLE: &str = "/proc/net/route";

pub const WHAT_TO_SET: &str = "Set `dashboard.bind` to the address a browser on your network should reach, \
     for example `resolute config set dashboard.bind 192.168.1.20`, then run `resolute daemon restart`; \
     `resolute config set dashboard.bind 127.0.0.1` keeps it on this machine.";

pub fn not_found_sentence(why: &str) -> String {
    format!("`dashboard.bind = \"home\"` found no home-network address, so the dashboard listens on this machine only: {why}. {WHAT_TO_SET}")
}

fn a_home_interface(name: &str, point_to_point: bool) -> bool {
    name != "lo" && super::home_network::an_interface_home_can_be_on(name, point_to_point)
}

const RTF_UP: u32 = 0x1;
const RTF_GATEWAY: u32 = 0x2;

fn a_home_address(address: IpAddr) -> bool {
    matches!(address, IpAddr::V4(v4) if v4.is_private())
}

fn default_routes(table: &str) -> Vec<String> {
    let mut held: Vec<(u64, String)> = Vec::new();
    for line in table.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 8 {
            continue;
        }
        let through_a_gateway = u32::from_str_radix(fields[3], 16).is_ok_and(|flags| flags & (RTF_UP | RTF_GATEWAY) == RTF_UP | RTF_GATEWAY);
        if fields[1] != "00000000" || fields[7] != "00000000" || !through_a_gateway {
            continue;
        }
        let metric = fields[6].parse::<u64>().unwrap_or(u64::MAX);
        held.push((metric, fields[0].to_string()));
    }
    held.sort_by_key(|(metric, _)| *metric);
    let mut names: Vec<String> = Vec::new();
    for (_, name) in held {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

pub fn find_the_home_address(route_table: &str, interfaces: &[(String, IpAddr, bool)]) -> Result<Found, String> {
    let routes = default_routes(route_table);
    if routes.is_empty() {
        return Err("this machine has no IPv4 default route through a gateway, so no interface is the one its home network is on".to_string());
    }
    let mut first_why: Option<String> = None;
    for interface in &routes {
        let point_to_point = interfaces.iter().any(|(name, _, point_to_point)| name == interface && *point_to_point);
        if !a_home_interface(interface, point_to_point) {
            first_why.get_or_insert_with(|| format!("the default route leaves through {interface}, a loopback, point-to-point, tunnel or container interface, which is not a home network"));
            continue;
        }
        let held: Vec<IpAddr> = interfaces
            .iter()
            .filter(|(name, address, _)| name == interface && address.is_ipv4())
            .map(|(_, address, _)| *address)
            .collect();
        if let Some(address) = held.iter().copied().find(|address| a_home_address(*address)) {
            return Ok(Found { interface: interface.clone(), address });
        }
        first_why.get_or_insert_with(|| match held.first() {
            Some(address) => format!("{interface} carries the default route and its address {address} is not a private home-network address (10.x, 172.16 to 172.31, 192.168.x), so listening there would put the dashboard on the internet"),
            None => format!("{interface} carries the default route and has no IPv4 address"),
        });
    }
    Err(first_why.unwrap_or_default())
}

pub fn interfaces_here() -> Vec<(String, IpAddr, bool)> {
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
            if !entry.ifa_name.is_null()
                && !entry.ifa_addr.is_null()
                && i32::from((*entry.ifa_addr).sa_family) == libc::AF_INET
            {
                let name = std::ffi::CStr::from_ptr(entry.ifa_name).to_string_lossy().to_string();
                let held = &*(entry.ifa_addr as *const libc::sockaddr_in);
                let point_to_point = entry.ifa_flags & (libc::IFF_POINTOPOINT as libc::c_uint) != 0;
                found.push((name, IpAddr::from(u32::from_be(held.sin_addr.s_addr).to_be_bytes()), point_to_point));
            }
            at = entry.ifa_next;
        }
        libc::freeifaddrs(first);
    }
    found
}

pub fn detect_here() -> Result<Found, String> {
    let table = std::fs::read_to_string(ROUTE_TABLE)
        .map_err(|why| format!("the route table {ROUTE_TABLE} could not be read ({why})"))?;
    find_the_home_address(&table, &interfaces_here())
}

pub fn hostname_here() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.'))
}

pub fn admitted_names(address: IpAddr, hostname: Option<&str>) -> Vec<String> {
    let mut names = vec![address.to_string()];
    if let Some(hostname) = hostname.map(str::trim).filter(|name| !name.is_empty()) {
        names.push(hostname.to_string());
        if !hostname.to_ascii_lowercase().ends_with(".local") {
            names.push(format!("{hostname}.local"));
        }
    }
    names
}

pub const REMEMBERED: &str = "dashboard-home-address";

pub fn remember_the_home_address(root: &std::path::Path, address: IpAddr) -> Result<Option<IpAddr>, String> {
    let path = root.join(REMEMBERED);
    let before = std::fs::File::open(&path)
        .ok()
        .and_then(|file| {
            let mut text = String::new();
            std::io::Read::read_to_string(&mut std::io::Read::take(file, 64), &mut text).ok().map(|_| text)
        })
        .and_then(|text| text.trim().parse::<IpAddr>().ok());
    if before == Some(address) {
        return Ok(None);
    }
    crate::storage::atomic::write_replace(
        &path,
        format!("{address}\n").as_bytes(),
        crate::storage::perms::Policy::default(),
        crate::storage::perms::Class::Data,
    )
    .map_err(|why| format!("{} could not be written ({why})", path.display()))?;
    Ok(before)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "Iface Destination Gateway  Flags RefCnt Use Metric Mask MTU Window IRTT\n";

    fn table(rows: &[&str]) -> String {
        let mut text = HEADER.to_string();
        for row in rows {
            text.push_str(row);
            text.push('\n');
        }
        text
    }

    fn at(name: &str, address: &str) -> (String, IpAddr, bool) {
        (name.to_string(), address.parse().unwrap(), false)
    }

    fn point_to_point(name: &str, address: &str) -> (String, IpAddr, bool) {
        (name.to_string(), address.parse().unwrap(), true)
    }

    #[test]
    fn a_point_to_point_link_or_a_default_route_without_a_gateway_is_never_the_home_network() {
        let routes = table(&[
            "nordlynx 00000000 0100050A 0003 0 0 0 00000000 0 0 0",
            "proton0 00000000 00000000 0001 0 0 10 00000000 0 0 0",
            "enp3s0 00000000 0101A8C0 0003 0 0 100 00000000 0 0 0",
        ]);
        let interfaces = [point_to_point("nordlynx", "10.5.0.2"), at("proton0", "10.2.0.2"), at("enp3s0", "192.168.1.20")];
        assert_eq!(
            find_the_home_address(&routes, &interfaces),
            Ok(Found { interface: "enp3s0".to_string(), address: "192.168.1.20".parse().unwrap() }),
            "a VPN carrying the default route was taken for the home network"
        );
        let only_the_vpn = table(&["nordlynx 00000000 0100050A 0003 0 0 0 00000000 0 0 0"]);
        let why = find_the_home_address(&only_the_vpn, &[point_to_point("nordlynx", "10.5.0.2")]).expect_err("a point-to-point link");
        assert!(why.contains("nordlynx") && why.contains("point-to-point"), "{why}");
        let no_gateway = table(&["proton0 00000000 00000000 0001 0 0 0 00000000 0 0 0"]);
        assert!(find_the_home_address(&no_gateway, &[at("proton0", "10.2.0.2")]).is_err(), "a default route without a gateway was taken for the home network");
        let with_gateway = table(&["eth0 00000000 0101A8C0 0003 0 0 0 00000000 0 0 0"]);
        assert!(find_the_home_address(&with_gateway, &[at("eth0", "192.168.1.20")]).is_ok(), "the control: a default route through a gateway on the box's own card is home");
    }

    #[test]
    fn the_home_address_is_the_private_address_of_the_interface_with_the_default_route() {
        let routes = table(&[
            "docker0 000011AC 00000000 0001 0 0 0 0000FFFF 0 0 0",
            "enp3s0 00000000 0101A8C0 0003 0 0 100 00000000 0 0 0",
            "enp3s0 0001A8C0 00000000 0001 0 0 100 00FFFFFF 0 0 0",
        ]);
        let interfaces = [at("lo", "127.0.0.1"), at("docker0", "172.17.0.1"), at("enp3s0", "192.168.1.20")];
        assert_eq!(
            find_the_home_address(&routes, &interfaces),
            Ok(Found { interface: "enp3s0".to_string(), address: "192.168.1.20".parse().unwrap() })
        );
    }

    #[test]
    fn a_tunnel_or_bridge_carrying_the_default_route_is_passed_over_for_the_home_interface() {
        let routes = table(&[
            "wg0 00000000 00000000 0001 0 0 50 00000000 0 0 0",
            "eth0 00000000 0100000A 0003 0 0 600 00000000 0 0 0",
        ]);
        let interfaces = [at("wg0", "10.8.0.2"), at("eth0", "10.0.0.7")];
        assert_eq!(find_the_home_address(&routes, &interfaces).map(|found| found.interface), Ok("eth0".to_string()));
        for tunnel in ["docker0", "br-1a2b", "veth9", "virbr0", "tailscale0", "wg1", "lo"] {
            let only = table(&[&format!("{tunnel} 00000000 00000000 0003 0 0 0 00000000 0 0 0")]);
            let why = find_the_home_address(&only, &[at(tunnel, "192.168.122.1")]).expect_err(tunnel);
            assert!(why.contains(tunnel) && why.contains("not a home network"), "{tunnel}: {why}");
        }
    }

    #[test]
    fn no_route_a_public_address_or_no_address_finds_nothing_and_says_why() {
        let none = find_the_home_address(&table(&[]), &[at("eth0", "192.168.1.20")]).expect_err("no default route");
        assert!(none.contains("no IPv4 default route"), "{none}");
        let public = table(&["eth0 00000000 01020304 0003 0 0 0 00000000 0 0 0"]);
        let why = find_the_home_address(&public, &[at("eth0", "203.0.113.9")]).expect_err("a public address");
        assert!(why.contains("203.0.113.9") && why.contains("not a private"), "{why}");
        let bare = find_the_home_address(&public, &[at("lo", "127.0.0.1")]).expect_err("no address");
        assert!(bare.contains("has no IPv4 address"), "{bare}");
        let down = table(&["eth0 00000000 01020304 0002 0 0 0 00000000 0 0 0"]);
        assert!(find_the_home_address(&down, &[at("eth0", "192.168.1.20")]).is_err(), "a route that is not up was taken");
        let sentence = not_found_sentence(&why);
        assert!(sentence.contains("resolute config set dashboard.bind") && sentence.contains("resolute daemon restart"), "{sentence}");
    }

    #[test]
    fn the_admitted_names_are_the_address_the_hostname_and_its_local_name() {
        let address: IpAddr = "192.168.1.20".parse().unwrap();
        assert_eq!(
            admitted_names(address, Some("resolute-box")),
            vec!["192.168.1.20".to_string(), "resolute-box".to_string(), "resolute-box.local".to_string()]
        );
        assert_eq!(admitted_names(address, None), vec!["192.168.1.20".to_string()]);
    }

    #[test]
    fn a_changed_home_address_is_reported_once_and_an_unchanged_one_never() {
        let root = crate::storage::scratch::root().join(format!("home-address-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let first: IpAddr = "192.168.1.20".parse().unwrap();
        let moved: IpAddr = "192.168.1.31".parse().unwrap();
        let fresh = remember_the_home_address(&root, first);
        let same = remember_the_home_address(&root, first);
        let changed = remember_the_home_address(&root, moved);
        let again = remember_the_home_address(&root, moved);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(fresh, Ok(None));
        assert_eq!(same, Ok(None));
        assert_eq!(changed, Ok(Some(first)));
        assert_eq!(again, Ok(None));
    }
}
