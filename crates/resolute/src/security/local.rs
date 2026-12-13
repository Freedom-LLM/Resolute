use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};

pub fn interface_addresses() -> std::io::Result<Vec<IpAddr>> {
    #[cfg(test)]
    if let Some(held) = TEST_INTERFACES.with(|held| held.borrow().clone()) { return Ok(held); }
    let mut first: *mut libc::ifaddrs = std::ptr::null_mut();
    let mut found = Vec::new();
    // SAFETY: getifaddrs owns the list and sockaddr values until the single freeifaddrs call after this read-only walk.
    unsafe {
        if libc::getifaddrs(&mut first) != 0 { return Err(std::io::Error::last_os_error()); }
        let mut at = first;
        while !at.is_null() {
            let address = (*at).ifa_addr;
            if !address.is_null() {
                match i32::from((*address).sa_family) {
                    libc::AF_INET => found.push(IpAddr::V4(Ipv4Addr::from(u32::from_be((*(address as *const libc::sockaddr_in)).sin_addr.s_addr)))),
                    libc::AF_INET6 => found.push(IpAddr::V6(Ipv6Addr::from((*(address as *const libc::sockaddr_in6)).sin6_addr.s6_addr))),
                    _ => {},
                }
            }
            at = (*at).ifa_next;
        }
        libc::freeifaddrs(first);
    }
    Ok(found)
}

pub fn resolve_addresses(host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
    #[cfg(test)]
    if let Some(held) = TEST_RESOLUTION.with(|held| held.borrow().clone()) { return held.map_err(std::io::Error::from); }
    (host, port).to_socket_addrs().map(Iterator::collect)
}

pub const MOST_NAME_LOOKUPS_WAITING: usize = 16;

fn name_lookups_waiting() -> (std::sync::Arc<std::sync::atomic::AtomicUsize>, usize) {
    #[cfg(test)]
    if let Some(held) = TEST_LOOKUPS_WAITING.with(|held| held.borrow().clone()) { return held; }
    static WAITING: std::sync::OnceLock<std::sync::Arc<std::sync::atomic::AtomicUsize>> = std::sync::OnceLock::new();
    (WAITING.get_or_init(Default::default).clone(), MOST_NAME_LOOKUPS_WAITING)
}

struct AWaitingLookup(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl Drop for AWaitingLookup {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

pub fn resolve_addresses_within(host: &str, port: u16, within: std::time::Duration) -> std::io::Result<Vec<SocketAddr>> {
    #[cfg(test)]
    TEST_LOOKUP_COUNT.with(|count| count.set(count.get() + 1));
    #[cfg(test)]
    let held = TEST_RESOLUTION.with(|held| held.borrow().clone());
    #[cfg(test)]
    let takes = TEST_RESOLUTION_TAKES.with(std::cell::Cell::get);
    let (waiting, most) = name_lookups_waiting();
    let slot = AWaitingLookup(waiting.clone());
    if waiting.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= most {
        return Err(std::io::Error::new(std::io::ErrorKind::ResourceBusy, format!(
            "{most} earlier name lookups are still waiting on this machine's resolver, so `{host}` was not looked up. The resolver is not answering: the operator can check the DNS servers this machine uses (/etc/resolv.conf, or `resolvectl status` where systemd-resolved runs) and retry once names resolve again"
        )));
    }
    let named = host.to_string();
    let (sent, got) = std::sync::mpsc::channel();
    std::thread::Builder::new().name("name-lookup".into()).spawn(move || {
        let _slot = slot;
        #[cfg(test)]
        {
            std::thread::sleep(takes);
            if let Some(held) = held {
                let _ = sent.send(held.map_err(std::io::Error::from));
                return;
            }
        }
        let _ = sent.send((named.as_str(), port).to_socket_addrs().map(Iterator::collect));
    })?;
    let answered = match within.is_zero() {
        true => got.recv().ok(),
        false => got.recv_timeout(within).ok(),
    };
    answered.unwrap_or_else(|| Err(std::io::Error::new(std::io::ErrorKind::TimedOut, format!("no answer within {:.1} seconds", within.as_secs_f64()))))
}

#[cfg(test)]
thread_local! {
    static TEST_INTERFACES: std::cell::RefCell<Option<Vec<IpAddr>>> = const { std::cell::RefCell::new(None) };
    pub(crate) static TEST_LOOKUP_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static TEST_RESOLUTION: std::cell::RefCell<Option<Result<Vec<SocketAddr>, std::io::ErrorKind>>> = const { std::cell::RefCell::new(None) };
    static TEST_RESOLUTION_TAKES: std::cell::Cell<std::time::Duration> = const { std::cell::Cell::new(std::time::Duration::ZERO) };
    static TEST_LOOKUPS_WAITING: std::cell::RefCell<Option<(std::sync::Arc<std::sync::atomic::AtomicUsize>, usize)>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn with_a_slow_resolution<T>(addresses: Result<Vec<SocketAddr>, std::io::ErrorKind>, takes: std::time::Duration, run: impl FnOnce() -> T) -> T {
    struct Restore(std::time::Duration);
    impl Drop for Restore { fn drop(&mut self) { TEST_RESOLUTION_TAKES.with(|held| held.set(self.0)); } }
    let _restore = Restore(TEST_RESOLUTION_TAKES.with(|held| held.replace(takes)));
    with_resolution(addresses, run)
}

#[cfg(test)]
pub(crate) fn with_interfaces<T>(addresses: Vec<IpAddr>, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<Vec<IpAddr>>);
    impl Drop for Restore { fn drop(&mut self) { TEST_INTERFACES.with(|held| *held.borrow_mut() = self.0.take()); } }
    let _restore = Restore(TEST_INTERFACES.with(|held| held.replace(Some(addresses))));
    run()
}

#[cfg(test)]
pub(crate) fn with_resolution<T>(addresses: Result<Vec<SocketAddr>, std::io::ErrorKind>, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<Result<Vec<SocketAddr>, std::io::ErrorKind>>);
    impl Drop for Restore { fn drop(&mut self) { TEST_RESOLUTION.with(|held| *held.borrow_mut() = self.0.take()); } }
    let _restore = Restore(TEST_RESOLUTION.with(|held| held.replace(Some(addresses))));
    run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resolver_that_never_answers_holds_at_most_the_capped_number_of_lookup_threads() {
        let waiting = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let most = 3;
        TEST_LOOKUPS_WAITING.with(|held| *held.borrow_mut() = Some((waiting.clone(), most)));
        let address: SocketAddr = "192.0.2.1:443".parse().unwrap();
        let answers: Vec<std::io::Result<Vec<SocketAddr>>> = with_a_slow_resolution(Ok(vec![address]), std::time::Duration::from_secs(2), || {
            (0..most + 3).map(|_| resolve_addresses_within("hung.example", 443, std::time::Duration::from_millis(20))).collect()
        });
        let held_at_most = waiting.load(std::sync::atomic::Ordering::SeqCst);
        let refused: Vec<String> = answers.iter().filter_map(|answer| answer.as_ref().err()).filter(|why| why.kind() == std::io::ErrorKind::ResourceBusy).map(ToString::to_string).collect();
        let timed_out = answers.iter().filter(|answer| answer.as_ref().is_err_and(|why| why.kind() == std::io::ErrorKind::TimedOut)).count();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while waiting.load(std::sync::atomic::Ordering::SeqCst) > 0 && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let left = waiting.load(std::sync::atomic::Ordering::SeqCst);
        TEST_LOOKUPS_WAITING.with(|held| *held.borrow_mut() = None);
        eprintln!("measured {} lookups against a resolver that takes 2 s: {timed_out} timed out, {} refused, {held_at_most} lookup threads held at once, {left} left after they answered", most + 3, refused.len());
        assert_eq!(timed_out, most, "the control failed: the lookups under the cap did not each wait out their deadline");
        assert!(held_at_most <= most, "{held_at_most} lookup threads were waiting on a resolver that does not answer; at most {most} may be");
        assert_eq!(refused.len(), 3, "a lookup over the cap was started anyway: {answers:?}");
        assert!(refused.iter().all(|said| said.contains("hung.example") && said.contains("still waiting") && said.contains("resolv.conf")), "a refused lookup does not say what happened and who fixes it: {refused:?}");
        assert_eq!(left, 0, "a lookup thread kept its place after its resolver answered");
    }
}
