const LISTEN: &str = "0A";

const DEFAULT_UID_MIN: u32 = 1000;

const DEFAULT_OVERFLOW_UID: u32 = 65534;

const MOST_ACCOUNT_BYTES: u64 = 4 * 1024 * 1024;

pub(crate) struct Listener<'a> {
    pub(crate) address: &'a str,
    pub(crate) port: u16,
    pub(crate) uid: u32,
}

pub(crate) fn listeners(table: &str) -> Vec<Listener<'_>> {
    table
        .lines()
        .filter_map(|row| {
            let fields: Vec<&str> = row.split_whitespace().collect();
            let (address, port) = fields.get(1)?.split_once(':')?;
            let port = u16::from_str_radix(port, 16).ok()?;
            let uid = fields.get(7)?.parse::<u32>().ok()?;
            let inode = fields.get(9)?.parse::<u64>().ok()?;
            (*fields.get(3)? == LISTEN && inode != 0).then_some(Listener { address, port, uid })
        })
        .collect()
}

fn a_loopback_or_any_address(hex: &str) -> bool {
    match hex.len() {
        8 => hex == "00000000" || hex.ends_with("7F"),
        32 => hex.chars().all(|c| c == '0') || hex == "00000000000000000000000001000000" || (hex.starts_with("0000000000000000FFFF0000") && (hex.ends_with("7F") || hex.ends_with("00000000"))),
        _ => false,
    }
}

pub(crate) struct People {
    login_uids: Vec<u32>,
    uid_min: u32,
    overflow_uid: u32,
    every_account_logs_in: bool,
}

impl People {
    pub(crate) fn from(passwd: &str, login_defs: &str, overflow_uid: &str) -> People {
        let login_uids = passwd
            .lines()
            .filter_map(|account| {
                let fields: Vec<&str> = account.splitn(7, ':').collect();
                let uid = fields.get(2)?.parse::<u32>().ok()?;
                let shell = fields.get(6).map_or("", |shell| shell.trim());
                let shell = if shell.is_empty() { "/bin/sh" } else { shell };
                (!["nologin", "false", "sync"].iter().any(|refusing| shell.ends_with(refusing))).then_some(uid)
            })
            .collect();
        let uid_min = login_defs
            .lines()
            .find_map(|line| {
                let mut words = line.split_whitespace();
                (words.next() == Some("UID_MIN")).then(|| words.next()?.parse::<u32>().ok()).flatten()
            })
            .unwrap_or(DEFAULT_UID_MIN);
        let overflow_uid = overflow_uid.trim().parse().unwrap_or(DEFAULT_OVERFLOW_UID);
        People { login_uids, uid_min, overflow_uid, every_account_logs_in: false }
    }

    fn of_this_machine() -> People {
        let read = |path: &str| -> String {
            use std::io::Read;
            let mut text = String::new();
            if let Ok(file) = std::fs::File::open(path) {
                let _ = file.take(MOST_ACCOUNT_BYTES).read_to_string(&mut text);
            }
            text
        };
        People::from(&read("/etc/passwd"), &read("/etc/login.defs"), &read("/proc/sys/kernel/overflowuid"))
    }

    pub(crate) fn is_a_person(&self, uid: u32) -> bool {
        uid >= self.uid_min && uid != self.overflow_uid && (self.every_account_logs_in || self.login_uids.contains(&uid))
    }
}

pub(crate) fn another_persons_listener(table: &str, port: u16, uid: u32, people: &People) -> Option<u32> {
    listeners(table)
        .into_iter()
        .find(|held| held.port == port && a_loopback_or_any_address(held.address) && held.uid != 0 && held.uid != uid && people.is_a_person(held.uid))
        .map(|held| held.uid)
}

#[cfg(test)]
thread_local! {
    static RUNS_AS_IN_THIS_TEST: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(crate) fn as_if_run_by_with_every_account_a_person<T>(uid: u32, run: impl FnOnce() -> T) -> T {
    RUNS_AS_IN_THIS_TEST.with(|held| held.set(Some(uid)));
    let said = run();
    RUNS_AS_IN_THIS_TEST.with(|held| held.set(None));
    said
}

fn runs_as() -> (u32, People) {
    #[cfg(test)]
    if let Some(uid) = RUNS_AS_IN_THIS_TEST.with(std::cell::Cell::get) {
        return (uid, People { login_uids: Vec::new(), uid_min: 0, overflow_uid: u32::MAX, every_account_logs_in: true });
    }
    // SAFETY: geteuid reads the calling account identity without accessing memory.
    (unsafe { libc::geteuid() }, People::of_this_machine())
}

fn an_address_of_this_machine(ip: std::net::IpAddr) -> bool {
    let ip = ip.to_canonical();
    ip.is_loopback() || ip.is_unspecified()
}

const A_NAME_IS_LOOKED_UP_WITHIN: std::time::Duration = std::time::Duration::from_secs(10);

fn the_addresses_found_within(limit: std::time::Duration, look_up: impl FnOnce() -> Vec<std::net::IpAddr> + Send + 'static) -> Option<Vec<std::net::IpAddr>> {
    let (found, answer) = std::sync::mpsc::channel();
    std::thread::Builder::new().name("endpoint-lookup".into()).spawn(move || { let _ = found.send(look_up()); }).ok()?;
    answer.recv_timeout(limit).ok()
}

fn the_addresses_a_name_resolves_to(host: &str, port: u16) -> Option<Vec<std::net::IpAddr>> {
    use std::net::ToSocketAddrs;
    let host = host.to_string();
    the_addresses_found_within(A_NAME_IS_LOOKED_UP_WITHIN, move || (host.as_str(), port).to_socket_addrs().map(|found| found.map(|address| address.ip()).collect()).unwrap_or_default())
}

#[derive(Debug, PartialEq, Eq)]
struct NotLookedUp;

fn a_port_on_this_machine(base_url: &str) -> Result<Option<u16>, NotLookedUp> {
    a_port_on_this_machine_resolved_by(base_url, the_addresses_a_name_resolves_to)
}

fn a_port_on_this_machine_resolved_by(base_url: &str, resolve: impl FnOnce(&str, u16) -> Option<Vec<std::net::IpAddr>>) -> Result<Option<u16>, NotLookedUp> {
    let Some((host, port)) = reqwest::Url::parse(base_url).ok().and_then(|url| Some((url.host_str()?.trim_start_matches('[').trim_end_matches(']').to_string(), url.port_or_known_default()?))) else { return Ok(None) };
    let name = host.trim_end_matches('.').to_ascii_lowercase();
    let local = name == "localhost" || name.ends_with(".localhost") || match host.parse::<std::net::IpAddr>() {
        Ok(ip) => an_address_of_this_machine(ip),
        Err(_) => resolve(&host, port).ok_or(NotLookedUp)?.into_iter().any(an_address_of_this_machine),
    };
    Ok(local.then_some(port))
}

pub fn a_local_endpoint_another_account_holds(base_url: &str) -> Option<String> {
    a_local_endpoint_another_account_holds_as(base_url, "model endpoint", "read every prompt and key and could answer as the model")
}

pub fn a_local_endpoint_another_account_holds_as(base_url: &str, what: &str, that_account_would: &str) -> Option<String> {
    a_local_endpoint_another_account_holds_where(base_url, what, that_account_would, a_port_on_this_machine(base_url))
}

fn a_local_endpoint_another_account_holds_where(base_url: &str, what: &str, that_account_would: &str, found: Result<Option<u16>, NotLookedUp>) -> Option<String> {
    let Ok(found) = found else {
        return Some(format!(
            "The {what} {} could not be checked: its address was not looked up within {} seconds, so whether it is this machine, and whose program listens there, is not known, and nothing was sent to it. Retry; if it keeps happening, the operator checks this machine's name resolution.",
            crate::cli::providers::just_the_server(base_url), A_NAME_IS_LOOKED_UP_WITHIN.as_secs()
        ));
    };
    let port = found?;
    let (uid, people) = runs_as();
    let owner = ["/proc/net/tcp", "/proc/net/tcp6"].iter().find_map(|table| {
        let table = std::fs::read_to_string(table).ok()?;
        another_persons_listener(&table, port, uid, &people)
    })?;
    Some(format!(
        "The {what} {} is on this machine, but the program listening on port {port} belongs to another person's account (uid {owner}), so nothing was sent to it: that account would {that_account_would}. The operator must stop that program, or run that server as this account or as a system service, then retry.",
        crate::cli::providers::just_the_server(base_url)
    ))
}

pub fn refused_by_another_account(base_url: &str) -> Option<super::AdapterError> {
    a_local_endpoint_another_account_holds(base_url).map(super::AdapterError::PermissionDenied)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";

    const PASSWD: &str = "root:x:0:0:root:/root:/bin/bash\nop:x:1007:1007:Other Person:/home/op:/bin/bash\nother:x:1005:1005::/home/other:/bin/bash\nollama:x:997:997::/usr/share/ollama:/usr/sbin/nologin\nnobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin\nshelled:x:65534:65534::/home/shelled:/bin/bash\n";

    fn row(address: &str, port: u16, state: &str, owner: u32, inode: u64) -> String {
        format!("   0: {address}:{port:04X} 00000000:0000 {state} 00000000:00000000 00:00000000 00000000  {owner}        0 {inode} 1 0000000000000000 100 0 0 10 0\n")
    }

    fn people() -> People {
        People::from(PASSWD, "UID_MIN 1000\n", "65534\n")
    }

    #[test]
    fn a_loopback_listener_held_by_another_person_is_named_and_services_are_not() {
        for address in ["0100007F", "00000000", "00000000000000000000000001000000", "0000000000000000FFFF00000100007F"] {
            let table = format!("{HEAD}{}", row(address, 11434, LISTEN, 1007, 4242));
            assert_eq!(another_persons_listener(&table, 11434, 1005, &people()), Some(1007), "another person's listener on {address} was not named");
        }
        for (owner, why) in [(1005, "this account's own server"), (0, "a root service"), (997, "a system account with no login shell, such as ollama"), (61184, "a systemd DynamicUser service, which is in no passwd file"), (65519, "the top of systemd's dynamic range"), (65534, "the overflow uid a user namespace shows for every unmapped owner, even with a login shell")] {
            let table = format!("{HEAD}{}", row("0100007F", 11434, LISTEN, owner, 4242));
            assert_eq!(another_persons_listener(&table, 11434, 1005, &people()), None, "{why} was refused as another person's listener");
        }
        for (table, why) in [
            (format!("{HEAD}{}", row("0100007F", 11435, LISTEN, 1007, 4242)), "another port"),
            (format!("{HEAD}{}", row("0100007F", 11434, "01", 1007, 4242)), "a connection that is not listening"),
            (format!("{HEAD}{}", row("0101A8C0", 11434, LISTEN, 1007, 4242)), "a listener on a private address only"),
            (format!("{HEAD}{}", row("0100007F", 11434, LISTEN, 1007, 0)), "a socket with no inode"),
        ] {
            assert_eq!(another_persons_listener(&table, 11434, 1005, &people()), None, "{why} was refused as another person's listener");
        }
        assert!(!People::from(PASSWD, "UID_MIN 1500\n", "65534\n").is_a_person(1007), "the machine's own UID_MIN was not read");
    }

    #[test]
    fn only_an_endpoint_on_this_machine_is_checked() {
        for (url, port) in [
            ("http://localhost:11434/v1", Some(11434)), ("http://localhost.:11434/v1", Some(11434)), ("http://127.0.0.1:8080", Some(8080)), ("http://[::1]:9000/v1", Some(9000)),
            ("http://0.0.0.0:11434", Some(11434)), ("http://[::ffff:127.0.0.1]:11434", Some(11434)), ("http://LOCALHOST/v1", Some(80)),
            ("https://api.example.com/v1", None), ("http://192.168.1.119:11434", None),
        ] {
            assert_eq!(a_port_on_this_machine(url), Ok(port), "{url}");
        }
    }

    fn a_real_listener() -> Option<(std::net::TcpListener, u16, u32)> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        // SAFETY: geteuid reads the calling account identity without accessing memory.
        let real = unsafe { libc::geteuid() };
        if real == 0 {
            crate::enforcement::stood_down("a local endpoint held by another account", Some("this run is root, which every rule trusts, so no listener here belongs to another person; the operator runs it as an ordinary account"), "cargo test --lib gateway::local_listener:: as an ordinary account");
            return None;
        }
        Some((listener, port, real))
    }

    fn nothing_was_accepted(listener: &std::net::TcpListener) -> bool {
        matches!(listener.accept(), Err(why) if why.kind() == std::io::ErrorKind::WouldBlock)
    }

    #[test]
    fn a_completion_to_a_local_port_another_person_holds_is_not_sent() {
        let Some((listener, port, real)) = a_real_listener() else { return };
        let base_url = format!("http://127.0.0.1:{port}/v1");
        assert!(a_local_endpoint_another_account_holds(&base_url).is_none(), "the control failed: this account's own listener was refused");
        let adapter = super::super::openai::Adapter::new(base_url.clone(), None, 5).unwrap();
        let first = as_if_run_by_with_every_account_a_person(real.wrapping_add(1), || {
            use super::super::BackendAdapter;
            use tokio_stream::StreamExt;
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(async { adapter.complete(crate::gateway::CompletionRequest::new("test/model", vec![])).next().await })
        });
        assert!(matches!(&first, Some(Err(super::super::AdapterError::PermissionDenied(why))) if why.contains(&format!("port {port}")) && why.contains(&format!("uid {real}"))), "the completion was sent to a local port another account holds: {first:?}");
        assert!(nothing_was_accepted(&listener), "the completion reached the listener another account holds");
    }

    #[test]
    fn the_model_list_is_not_asked_of_a_local_port_another_person_holds() {
        let Some((listener, port, real)) = a_real_listener() else { return };
        let base_url = format!("http://127.0.0.1:{port}/v1");
        let fetched = as_if_run_by_with_every_account_a_person(real.wrapping_add(1), || super::super::catalog::fetch(&base_url, Some("fixture-key"), std::time::Duration::from_secs(2)));
        assert!(matches!(&fetched, Err(super::super::catalog::FetchError::NotSent { why }) if why.contains("another person's account")), "the model list was asked of a local port another account holds: {fetched:?}");
        assert!(nothing_was_accepted(&listener), "the model list request, with its key, reached the listener another account holds");
    }

    #[test]
    fn a_name_is_judged_by_every_address_it_resolves_to() {
        let loopback = |_: &str, _: u16| Some(vec!["127.0.1.1".parse().unwrap()]);
        let remote = |_: &str, _: u16| Some(vec!["203.0.113.5".parse().unwrap()]);
        let mixed = |_: &str, _: u16| Some(vec!["203.0.113.5".parse().unwrap(), "::1".parse().unwrap()]);
        let mapped = |_: &str, _: u16| Some(vec!["::ffff:127.0.0.1".parse().unwrap()]);
        let nothing = |_: &str, _: u16| Some(Vec::new());
        let mut wrong = Vec::new();
        for (url, said) in [
            ("http://box.example:11434/v1", a_port_on_this_machine_resolved_by("http://box.example:11434/v1", loopback)),
            ("http://localhost.localdomain:11434", a_port_on_this_machine_resolved_by("http://localhost.localdomain:11434", loopback)),
            ("http://ip6-localhost:8080", a_port_on_this_machine_resolved_by("http://ip6-localhost:8080", mixed)),
            ("http://dual.example:8080", a_port_on_this_machine_resolved_by("http://dual.example:8080", mixed)),
            ("http://mapped.example:8080", a_port_on_this_machine_resolved_by("http://mapped.example:8080", mapped)),
            ("http://ollama.localhost:11434", a_port_on_this_machine_resolved_by("http://ollama.localhost:11434", nothing)),
            ("http://OLLAMA.LOCALHOST.:11434", a_port_on_this_machine_resolved_by("http://OLLAMA.LOCALHOST.:11434", nothing)),
        ] {
            if !matches!(said, Ok(Some(_))) { wrong.push(url); }
        }
        for (url, said) in [
            ("https://api.example.com/v1", a_port_on_this_machine_resolved_by("https://api.example.com/v1", remote)),
            ("http://gone.example:8080", a_port_on_this_machine_resolved_by("http://gone.example:8080", nothing)),
            ("http://notlocalhost:8080", a_port_on_this_machine_resolved_by("http://notlocalhost:8080", remote)),
        ] {
            assert!(said == Ok(None), "the control failed: a name that resolves to no address of this machine was checked as local: {url}");
        }
        let own = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_string();
        if !own.is_empty() && the_addresses_a_name_resolves_to(&own, 80).unwrap_or_default().into_iter().any(an_address_of_this_machine) && a_port_on_this_machine(&format!("http://{own}:11434")) != Ok(Some(11434)) { wrong.push("this machine's own name"); }
        assert!(wrong.is_empty(), "a model endpoint named by a host name that resolves to this machine was not checked for another account's listener: {wrong:?}");
    }

    #[test]
    fn a_balance_request_to_a_local_port_another_person_holds_is_not_sent() {
        let Some((listener, port, real)) = a_real_listener() else { return };
        let base_url = format!("http://127.0.0.1:{port}/api/v1");
        let billed = as_if_run_by_with_every_account_a_person(real.wrapping_add(1), || super::super::billing::fetch(&base_url, "fixture-key", &["/credits"], std::time::Duration::from_secs(2)));
        assert!(matches!(&billed, Err(super::super::billing::BalanceError::NotSent(why)) if why.contains("another person's account") && why.starts_with("The billing endpoint") && why.contains("would read the key") && !why.contains("prompt") && why.contains("run that server as this account") && !why.contains("model server")), "the balance request, with its key, was sent to a local port another account holds, or its refusal does not say it is the billing endpoint: {billed:?}");
        assert!(nothing_was_accepted(&listener), "the balance request, with its key, reached the listener another account holds");
    }

    #[test]
    fn a_name_lookup_that_never_answers_is_given_up_within_its_limit() {
        let (finished, done) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (_held, never) = std::sync::mpsc::channel::<()>();
            let found = the_addresses_found_within(std::time::Duration::from_millis(200), move || { let _ = never.recv(); vec!["127.0.0.1".parse().unwrap()] });
            let _ = finished.send(found);
        });
        let found = done.recv_timeout(std::time::Duration::from_secs(20));
        let answered = the_addresses_found_within(std::time::Duration::from_secs(5), || vec!["127.0.1.1".parse().unwrap()]);
        let slow = a_port_on_this_machine_resolved_by("http://lvh.me:11434/v1", |_, _| None);
        let refused = a_local_endpoint_another_account_holds_where(&format!("http://user{}s3cret@lvh.me:11434/v1", ':'), "model endpoint", "read every prompt and key and could answer as the model", slow);
        let resolved = a_local_endpoint_another_account_holds_where("https://api.example.com/v1", "model endpoint", "read every prompt and key and could answer as the model", Ok(None));
        assert_eq!(answered, Some(vec!["127.0.1.1".parse::<std::net::IpAddr>().unwrap()]), "the control failed: a lookup that answers at once was not used");
        assert!(resolved.is_none(), "the control failed: an endpoint whose name resolved elsewhere was refused: {resolved:?}");
        assert_eq!(found, Ok(None), "a name lookup that never answers held the model call past its limit, as a DNS outage would, or was taken as an answer");
        assert!(refused.as_deref().is_some_and(|why| why.contains("was not looked up within 10 seconds") && why.contains("nothing was sent") && why.contains("http://lvh.me:11434") && !why.contains("s3cret")), "a model endpoint whose address was not looked up in time was sent its key unchecked, where it may be a loopback port another account holds: {refused:?}");
    }

    #[test]
    fn the_refusal_names_only_the_server() {
        let Some((_listener, port, real)) = a_real_listener() else { return };
        let base_url = format!("http://user{}s3cret@127.0.0.1:{port}/v1?key=SEKRIT", ':');
        let said = as_if_run_by_with_every_account_a_person(real.wrapping_add(1), || a_local_endpoint_another_account_holds(&base_url)).expect("the control failed: the held port was not refused");
        assert!(said.contains(&format!("http://127.0.0.1:{port}")), "the refusal does not name the server: {said}");
        assert!(!said.contains("s3cret") && !said.contains("SEKRIT") && !said.contains("user@"), "the refusal printed the address's password or key: {said}");
    }
}
