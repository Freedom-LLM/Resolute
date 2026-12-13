use std::io::{Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::dashboard_tls::Conn;
use super::log::DaemonLog;

pub const REQUEST_DEADLINE: Duration = Duration::from_secs(10);
const MAX_HEAD_BYTES: usize = 16 * 1024;

pub const PREFERRED_PORT: u16 = 1776;
pub const LAST_ASCENDING_PORT: u16 = 1800;
pub const LOOPBACK: &str = "127.0.0.1";

pub struct Asset {
    pub path: &'static str,
    pub bytes: &'static [u8],
    pub content_type: &'static str,
}

pub const ASSETS: &[Asset] = &[
    Asset {
        path: "/",
        bytes: include_bytes!("../../assets/dashboard/index.html"),
        content_type: "text/html; charset=utf-8",
    },
    Asset {
        path: "/index.html",
        bytes: include_bytes!("../../assets/dashboard/index.html"),
        content_type: "text/html; charset=utf-8",
    },
    Asset {
        path: "/assets/index.js",
        bytes: include_bytes!("../../assets/dashboard/assets/index.js"),
        content_type: "text/javascript; charset=utf-8",
    },
    Asset {
        path: "/assets/index.css",
        bytes: include_bytes!("../../assets/dashboard/assets/index.css"),
        content_type: "text/css; charset=utf-8",
    },
    Asset {
        path: "/assets/cinzel-700-latin.woff2",
        bytes: include_bytes!("../../assets/dashboard/assets/cinzel-700-latin.woff2"),
        content_type: "font/woff2",
    },
    Asset {
        path: "/OFL.txt",
        bytes: include_bytes!("../../assets/dashboard/OFL.txt"),
        content_type: "text/plain; charset=utf-8",
    },
    Asset {
        path: "/LICENSE-react.txt",
        bytes: include_bytes!("../../assets/dashboard/LICENSE-react.txt"),
        content_type: "text/plain; charset=utf-8",
    },
];

pub fn asset_for(path: &str) -> Option<&'static Asset> {
    let path = path.split('?').next().unwrap_or(path);
    ASSETS.iter().find(|asset| asset.path == path)
}

pub fn authority_name(host: &str) -> Option<&str> {
    if host.is_empty() || host.bytes().any(|b| b.is_ascii_whitespace() || b == b',') {
        return None;
    }
    if let Some(rest) = host.strip_prefix('[') {
        return match rest.split_once(']') {
            Some((inside, tail)) if inside.parse::<std::net::Ipv6Addr>().is_ok() && (tail.is_empty() || tail.strip_prefix(':').is_some_and(|port| !port.is_empty() && port.parse::<u16>().is_ok())) => Some(inside),
            _ => None,
        };
    }
    match host.rsplit_once(':') {
        Some((before, port)) if !before.is_empty() && !before.contains(':') && !port.is_empty() && port.parse::<u16>().is_ok() => {
            Some(before)
        }
        Some(_) => None,
        None => Some(host),
    }
}

pub fn host_is_loopback(host: &str) -> bool {
    let Some(name) = authority_name(host) else {
        return false;
    };
    if name.eq_ignore_ascii_case("localhost") {
        return true;
    }
    match name.parse::<IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) => false,
    }
}

pub fn origin_authority(origin: &str) -> Option<&str> {
    let origin = origin.trim();
    let rest = match origin.split_once("://") {
        Some((scheme, rest))
            if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") =>
        {
            rest
        }
        _ => return None,
    };
    if rest.is_empty() || rest.contains('/') {
        return None;
    }
    Some(rest)
}

pub fn bind_is_loopback(bind: &str) -> bool {
    match bind.trim().parse::<IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) => bind.trim().eq_ignore_ascii_case("localhost"),
    }
}

pub fn bind_is_every_interface(bind: &str) -> bool {
    matches!(bind.trim().parse::<IpAddr>(), Ok(ip) if ip.is_unspecified())
}

pub const HOME: &str = "home";

pub fn bind_is_home(bind: &str) -> bool {
    bind.trim().eq_ignore_ascii_case(HOME)
}

pub fn listens_first_on(bind: &str) -> &str {
    if bind_is_home(bind) { LOOPBACK } else { bind.trim() }
}

pub fn dashboard_scheme_and_fingerprint(layout: &crate::storage::Layout) -> (&'static str, Option<String>) {
    let config = crate::config::load_for_the_daemon(layout.root()).ok();
    let settings = settings_from(config.as_ref());
    match super::dashboard_tls::speaks_tls(HOME, settings.tls, settings.plain_http_on_the_network) {
        Ok(false) => ("http", None),
        _ => ("https", super::dashboard_tls::fingerprint_on_disk(layout.root())),
    }
}

pub fn bound_where_it_said(bind: &str, bound: IpAddr) -> Result<(), String> {
    if !bind_is_loopback(bind) || bound.is_loopback() {
        return Ok(());
    }
    Err(format!(
        "refusing to serve the dashboard: `dashboard.bind` is `{bind}`, an address that \
         stays on this machine, and it resolved to {bound}, which a network interface \
         answers for. This server speaks plain HTTP, so serving it there would put the \
         session on the wire in clear text without anyone having asked for that. Set \
         `dashboard.bind` to the address you mean, or to {LOOPBACK} to keep it here."
    ))
}

pub fn on_the_wire(bind: &str) -> Option<String> {
    if bind_is_loopback(bind) {
        return None;
    }
    Some(format!(
        "the dashboard is bound to {bind}, which a network interface answers for. \
         This server speaks plain HTTP, so every request and every answer crosses \
         that network in clear text, and a browser reaching it by anything but a \
         loopback address treats the page as an insecure context. The launch token \
         still gates every request that reaches a session; the page's own files are \
         served to anything the Host check admits. Bind {LOOPBACK} to keep it off \
         the wire."
    ))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reachable {
    pub bind: String,
    pub also: Vec<String>,
    pub behind_a_proxy: bool,
    pub home: Option<HomeNetwork>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HomeNetwork {
    pub address: IpAddr,
    pub names: Vec<String>,
}

impl Default for Reachable {
    fn default() -> Reachable {
        Reachable {
            bind: LOOPBACK.to_string(),
            also: Vec::new(),
            behind_a_proxy: false,
            home: None,
        }
    }
}

impl Reachable {
    pub fn at(bind: &str, served_as: &str) -> Reachable {
        Reachable {
            bind: bind.trim().to_string(),
            also: served_as
                .split(',')
                .map(str::trim)
                .filter(|held| !held.is_empty())
                .map(str::to_string)
                .collect(),
            behind_a_proxy: false,
            home: None,
        }
    }

    pub fn on_the_home_network(mut self, address: IpAddr, names: Vec<String>) -> Reachable {
        self.home = Some(HomeNetwork { address, names });
        self
    }

    pub fn behind_a_proxy(mut self, declared: bool) -> Reachable {
        self.behind_a_proxy = declared;
        self
    }

    pub fn admits_host(&self, host: &str) -> bool {
        if host_is_loopback(host) {
            return true;
        }
        let Some(name) = authority_name(host) else {
            return false;
        };
        if self.also.iter().any(|held| name.eq_ignore_ascii_case(held)) {
            return true;
        }
        if bind_is_home(&self.bind) {
            return self.home.as_ref().is_some_and(|home| {
                home.names.iter().any(|held| name.eq_ignore_ascii_case(held))
                    || name.parse::<IpAddr>().is_ok_and(|ip| ip == home.address)
            });
        }
        if bind_is_every_interface(&self.bind) {
            return false;
        }
        name.eq_ignore_ascii_case(&self.bind)
    }

    pub fn admits_origin(&self, origin: &str) -> bool {
        origin_authority(origin).is_some_and(|held| self.admits_host(held))
    }
}

pub fn ports_to_try(remembered: Option<u16>) -> Vec<u16> {
    let mut attempts: Vec<u16> = Vec::new();
    if let Some(port) = remembered {
        attempts.push(port);
    }
    attempts.push(PREFERRED_PORT);
    attempts.extend((PREFERRED_PORT + 1)..=LAST_ASCENDING_PORT);
    let mut tried: Vec<u16> = Vec::new();
    for port in attempts {
        if !tried.contains(&port) {
            tried.push(port);
        }
    }
    tried
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bound {
    Remembered,
    Preferred,
    Ascending,
    Asked,
    Kernel,
}

impl Bound {
    pub fn as_str(&self) -> &'static str {
        match self {
            Bound::Remembered => "remembered",
            Bound::Preferred => "preferred",
            Bound::Ascending => "ascending",
            Bound::Asked => "asked",
            Bound::Kernel => "kernel",
        }
    }

    pub fn parse(said: &str) -> Option<Bound> {
        [
            Bound::Remembered,
            Bound::Preferred,
            Bound::Ascending,
            Bound::Asked,
            Bound::Kernel,
        ]
        .into_iter()
        .find(|route| route.as_str() == said)
    }

    fn of(port: u16, remembered: Option<u16>) -> Bound {
        match (remembered, port) {
            (Some(port_remembered), bound) if port_remembered == bound => Bound::Remembered,
            (_, PREFERRED_PORT) => Bound::Preferred,
            _ => Bound::Ascending,
        }
    }
}

pub fn bind_first_free(bind: &str, ports: &[u16]) -> Option<TcpListener> {
    for port in ports {
        if let Ok(listener) = TcpListener::bind((bind, *port)) {
            return Some(listener);
        }
    }
    None
}

pub fn bind_ascending(bind: &str, remembered: Option<u16>) -> Result<(TcpListener, Bound), String> {
    if let Some(port) = remembered {
        return TcpListener::bind((bind, port))
            .map(|listener| (listener, if port == 0 { Bound::Asked } else { Bound::Remembered }))
            .map_err(|why| format!("`dashboard.port = {port}` could not bind {bind}:{port}: {why}. Free that listener (inspect it with `ss -ltnp`) or change `dashboard.port`."));
    }
    if let Some(listener) = bind_first_free(bind, &ports_to_try(remembered)) {
        let port = listener
            .local_addr()
            .map_err(|err| format!("the dashboard listener bound and has no address: {err}"))?
            .port();
        return Ok((listener, Bound::of(port, remembered)));
    }
    bind_any_port(bind)
        .map(|listener| (listener, Bound::Kernel))
        .map_err(|err| {
            let asked = match remembered {
                Some(port) if port != PREFERRED_PORT => format!("on {port}, on {PREFERRED_PORT}"),
                _ => format!("on {PREFERRED_PORT}"),
            };
            format!(
                "the dashboard could not bind {bind} {asked}, on any port up to \
                 {LAST_ASCENDING_PORT}, or on a port of the kernel's choosing: {err}"
            )
        })
}

fn bind_ascending_with_home(bind: &str, home: IpAddr) -> Result<(TcpListener, Bound, Option<TcpListener>), String> {
    for port in ports_to_try(None) {
        let Ok(listener) = TcpListener::bind((bind, port)) else { continue; };
        match TcpListener::bind((home, port)) {
            Ok(second) => return Ok((listener, Bound::of(port, None), Some(second))),
            Err(why) if why.kind() == std::io::ErrorKind::AddrInUse => continue,
            Err(_) => return Ok((listener, Bound::of(port, None), None)),
        }
    }
    bind_any_port(bind)
        .map(|listener| (listener, Bound::Kernel, None))
        .map_err(|why| format!("after searching dashboard ports {PREFERRED_PORT} through {LAST_ASCENDING_PORT}, the kernel-chosen listener on {bind} could not bind: {why}. The operator can free a listener (inspect with `ss -ltnp`) or set `dashboard.port` to a port free on both {bind} and {home}."))
}

pub fn bind_any_port(bind: &str) -> std::io::Result<TcpListener> {
    TcpListener::bind((bind, 0))
}

static LIVE: std::sync::RwLock<Option<Live>> = std::sync::RwLock::new(None);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Live {
    pub bind: String,
    pub port: u16,
    pub how: Bound,
    pub launch: Option<String>,
    pub home: Option<IpAddr>,
    pub fingerprint: Option<String>,
    pub reissued: Option<String>,
}

pub const LAUNCH_FRAGMENT: &str = "#t=";

pub fn as_url_authority(bind: &str) -> String {
    match bind.parse::<IpAddr>() {
        Ok(ip) if ip.is_unspecified() => LOOPBACK.to_string(),
        Ok(IpAddr::V6(address)) => format!("[{address}]"),
        _ => bind.to_string(),
    }
}

pub fn serving_url_over(bind: &str, port: u16, secure: bool) -> String {
    let authority = as_url_authority(bind);
    let scheme = if secure && !host_is_loopback(&authority) { "https" } else { "http" };
    format!("{scheme}://{authority}:{port}/")
}

impl Live {
    pub fn serving_url(&self) -> String {
        serving_url_over(&self.bind, self.port, self.fingerprint.is_some())
    }

    pub fn signs_where_it_points(&self) -> bool {
        let printed = self.serving_url();
        let origin = printed.trim_end_matches('/');
        let reached = origin_authority(origin)
            .and_then(authority_name)
            .and_then(|host| std::net::ToSocketAddrs::to_socket_addrs(&(host, self.port)).ok())
            .and_then(|mut found| found.next());
        super::page_identity::speaks_for(origin, reached, super::carried::holds_every_loopback, false)
    }

    pub fn launch_url(&self) -> String {
        let minted = match links_for(self.port) {
            Some(access) => Some(access.launch_token()).filter(|token| !token.is_empty()),
            None => self.launch.clone(),
        };
        match minted {
            Some(token) => {
                let key = super::page_identity::the_key_a_link_carries().filter(|_| self.signs_where_it_points()).map(|key| format!("{}{key}", super::page_identity::IN_THE_LINK)).unwrap_or_default();
                format!("{}{LAUNCH_FRAGMENT}{token}{key}", self.serving_url())
            }
            None => self.serving_url(),
        }
    }
}

pub fn where_the_next_start_serves(live: &Live, settings: &Settings) -> Option<(u16, u16)> {
    if !settings.enabled || settings.behind_a_proxy {
        return None;
    }
    match settings.remembered_port {
        Some(port) if port != 0 && port != live.port => Some((live.port, port)),
        _ => None,
    }
}

pub fn where_a_restart_moves_the_dashboard(home: &std::path::Path) -> Option<(u16, u16)> {
    let live = serving_at()?;
    let config = crate::config::load_for_the_daemon(home).ok();
    where_the_next_start_serves(&live, &settings_from(config.as_ref()))
}

pub fn serving_at() -> Option<Live> {
    LIVE.read().ok().and_then(|held| held.clone())
}

static NOT_SERVING: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);

pub fn why_not_serving() -> Option<String> {
    NOT_SERVING.read().ok().and_then(|held| held.clone())
}

fn not_serving_because(why: Option<String>) {
    if let Ok(mut held) = NOT_SERVING.write() {
        *held = why;
    }
}

static HOME_UNFOUND: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);

pub fn why_not_on_the_home_network() -> Option<String> {
    HOME_UNFOUND.read().ok().and_then(|held| held.clone())
}

fn home_unfound_because(why: Option<String>) {
    if let Ok(mut held) = HOME_UNFOUND.write() {
        *held = why;
    }
}

fn publish(live: Live) {
    if let Ok(mut held) = LIVE.write() {
        *held = Some(live);
    }
}

static LINKS: std::sync::RwLock<Option<(u16, Arc<super::browser::Access>)>> = std::sync::RwLock::new(None);

fn links_for(port: u16) -> Option<Arc<super::browser::Access>> {
    LINKS
        .read()
        .ok()
        .and_then(|held| held.as_ref().filter(|(at, _)| *at == port).map(|(_, access)| access.clone()))
}

pub const MOST_CONNECTIONS: usize = 128;

pub const FULL: &str = "The daemon is answering as many dashboard connections as it takes at \
     once, so this one was turned away. It clears as soon as some finish; the page asks again \
     on its own.";

pub const MOST_FROM_ONE_SOURCE: usize = 16;

pub const KEPT_FOR_THIS_MACHINE: usize = 8;

pub const FIRST_BYTES_DEADLINE: Duration = Duration::from_secs(3);

pub const FULL_FROM_THIS_SOURCE: &str = "This address already holds as many dashboard connections as \
     one address may at once, so this one was turned away. It clears as soon as some of them finish; \
     the page asks again on its own.";

#[derive(Default)]
struct Places {
    open: std::sync::Mutex<(usize, std::collections::HashMap<String, usize>)>,
}

fn source_of(peer: Option<std::net::IpAddr>) -> Option<String> {
    match peer.map(|peer| peer.to_canonical()) {
        Some(peer) if peer.is_loopback() => None,
        Some(std::net::IpAddr::V4(v4)) => Some(v4.to_string()),
        Some(std::net::IpAddr::V6(v6)) => Some(format!("{}/64", std::net::Ipv6Addr::from(u128::from(v6) & (u128::MAX << 64)))),
        None => Some("an address that could not be read".to_string()),
    }
}

impl Places {
    fn take(self: &Arc<Places>, peer: Option<std::net::IpAddr>) -> Result<Counted, &'static str> {
        let source = source_of(peer);
        let mut held = self.open.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let (open, by_source) = &mut *held;
        match &source {
            None if *open >= MOST_CONNECTIONS => return Err(FULL),
            Some(_) if *open >= MOST_CONNECTIONS - KEPT_FOR_THIS_MACHINE => return Err(FULL),
            Some(key) if by_source.get(key).copied().unwrap_or(0) >= MOST_FROM_ONE_SOURCE => return Err(FULL_FROM_THIS_SOURCE),
            _ => {}
        }
        *open += 1;
        if let Some(key) = &source {
            *by_source.entry(key.clone()).or_insert(0) += 1;
        }
        Ok(Counted { places: Arc::clone(self), source })
    }
}

struct Counted {
    places: Arc<Places>,
    source: Option<String>,
}

impl Drop for Counted {
    fn drop(&mut self) {
        let mut held = self.places.open.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let (open, by_source) = &mut *held;
        *open = open.saturating_sub(1);
        if let Some(key) = &self.source
            && let Some(count) = by_source.get_mut(key)
        {
            *count = count.saturating_sub(1);
            if *count == 0 {
                by_source.remove(key);
            }
        }
    }
}

fn the_first_bytes_arrive(stream: &TcpStream) -> bool {
    let _ = stream.set_read_timeout(Some(FIRST_BYTES_DEADLINE));
    let arrived = matches!(stream.peek(&mut [0u8; 1]), Ok(read) if read > 0);
    let _ = stream.set_read_timeout(None);
    arrived
}

fn refuse_while_full(mut stream: TcpStream, why: &str) {
    let _ = stream.set_write_timeout(Some(Duration::from_millis(50)));
    let body = serde_json::json!({ "code": "unavailable", "message": why, "retry_after": 1, "error": why, "again": true }).to_string();
    let _ = stream.write_all(
        format!(
            "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json; charset=utf-8\r\n\
             Content-Length: {}\r\nRetry-After: 1\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    );
    let _ = stream.shutdown(std::net::Shutdown::Write);
    super::webhook::take_what_already_arrived(&mut stream);
}

pub const KEPT_TO_ITSELF: &str = "Content-Security-Policy: default-src 'self'; script-src 'self'; \
     style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self' blob:; font-src 'self' data:; connect-src 'self'; \
     object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'\r\n\
     X-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\n";

fn launch_of(port: u16, surface: Option<&Arc<super::browser::Surface>>) -> Option<String> {
    let surface = surface?;
    if let Ok(mut held) = LINKS.write() {
        *held = Some((port, surface.access.clone()));
    }
    None
}

fn withdraw(port: u16) {
    super::carried::let_go_of_the_carried_port(port);
    if let Ok(mut held) = LINKS.write()
        && held.as_ref().is_some_and(|(at, _)| *at == port) {
            *held = None;
        }
    if let Ok(mut held) = LIVE.write()
        && held.as_ref().is_some_and(|live| live.port == port) {
            *held = None;
        }
}

pub struct Server {
    stop: Arc<AtomicBool>,
    wake: Arc<std::sync::Mutex<Vec<std::net::SocketAddr>>>,
    pub bind: String,
    pub port: u16,
    pub home: Option<IpAddr>,
    pub fingerprint: Option<String>,
}

impl Server {
    pub fn browser_address(&self) -> String {
        serving_url_over(&self.bind, self.port, self.fingerprint.is_some())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        withdraw(self.port);
        self.stop.store(true, Ordering::SeqCst);
        for at in self.wake.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            let _ = TcpStream::connect(at);
        }
    }
}

pub fn serve(
    bind: &str,
    remembered: Option<u16>,
    log: Arc<DaemonLog>,
    surface: Option<Arc<super::browser::Surface>>,
) -> Result<Server, String> {
    serve_where(&Reachable::at(bind, ""), remembered, log, surface)
}

pub fn serve_where(
    reachable: &Reachable,
    remembered: Option<u16>,
    log: Arc<DaemonLog>,
    surface: Option<Arc<super::browser::Surface>>,
) -> Result<Server, String> {
    serve_secured(reachable, None, remembered, log, surface)
}

pub fn serve_secured(
    reachable: &Reachable,
    identity: Option<&super::dashboard_tls::Identity>,
    remembered: Option<u16>,
    log: Arc<DaemonLog>,
    surface: Option<Arc<super::browser::Surface>>,
) -> Result<Server, String> {
    let tls = identity.map(super::dashboard_tls::Identity::server_config).transpose()?;
    let fingerprint = identity.map(|identity| identity.fingerprint.clone());
    if let Some(surface) = &surface { super::device_door::recover(surface.registry.home())?; }
    let bind = listens_first_on(&reachable.bind).to_string();
    let bind = bind.as_str();
    let root = surface.as_ref().map(|surface| surface.registry.home().to_path_buf());
    let held_before = root.as_deref().map(super::carried::held_before_a_restart).unwrap_or_default();
    let answers_on: Vec<IpAddr> = std::net::ToSocketAddrs::to_socket_addrs(&(bind, 0)).map(|found| found.map(|at| at.ip()).collect()).unwrap_or_default();
    let planned = super::carried::where_to_listen(&answers_on, remembered, &super::carried::carried_addresses(), &held_before);
    if !matches!(planned, super::carried::Listen::Carried(_)) {
        super::carried::let_the_handed_go();
        super::carried::hold_only(&[]);
    }
    let (listener, how, mut reserved_home) = match (planned, remembered, reachable.home.as_ref()) {
        (super::carried::Listen::Carried(at), _, _) => {
            let listener = super::carried::take_carried(at).ok_or_else(|| format!("the dashboard listener carried across the restart on {at} was gone when it was taken. The operator runs `resolute daemon restart`."))?;
            (listener, Bound::of(at.port(), remembered), None)
        }
        (super::carried::Listen::Exactly(port), _, _) => {
            let listener = TcpListener::bind((bind, port)).map_err(|why| {
                if let Some(root) = root.as_deref() {
                    super::carried::a_restart_did_not_happen(root);
                }
                super::carried::not_back_where_it_was(bind, port, &why)
            })?;
            (listener, Bound::of(port, remembered), None)
        }
        (super::carried::Listen::AsConfigured, None, Some(network)) => bind_ascending_with_home(bind, network.address)?,
        (super::carried::Listen::AsConfigured, _, _) => {
            let (listener, how) = bind_ascending(bind, remembered)?;
            (listener, how, None)
        }
    };
    let bound = listener
        .local_addr()
        .map_err(|err| format!("the dashboard listener bound and has no address: {err}"))?;
    bound_where_it_said(bind, bound.ip())?;
    match &fingerprint {
        Some(fingerprint) => log.write(&format!(
            "dashboard: serving HTTPS with this machine's own certificate, SHA-256 {fingerprint}; a \
             browser warns about it the first time and the fingerprint it shows should match this one"
        )),
        None => if let Some(notice) = on_the_wire(bind) {
            log.write(&format!("dashboard: {notice}"));
        },
    }
    let port = bound.port();
    let mut listeners = vec![listener];
    let mut wake = vec![bound];
    let mut home = None;
    let mut home_retried = None;
    if let Some(network) = &reachable.home {
        let second = reserved_home.take().or_else(|| super::carried::take_carried(std::net::SocketAddr::new(network.address, port))).map(Ok).unwrap_or_else(|| TcpListener::bind((network.address, port)));
        match second.and_then(|second| second.local_addr().map(|at| (second, at))) {
            Ok((second, at)) => {
                if let Some(notice) = on_the_wire(&network.address.to_string()).filter(|_| fingerprint.is_none()) {
                    log.write(&format!("dashboard: {notice}"));
                }
                listeners.push(second);
                wake.push(at);
                home = Some(network.address);
            }
            Err(why) => {
                let said = format!(
                    "the home-network address {} could not be bound on port {port} ({why}), so the dashboard \
                     listens on this machine only for now. Free that port on {} (inspect it with `ss -ltnp`): \
                     the dashboard starts listening there within a few seconds of it coming free, with no restart. \
                     Or set `dashboard.port` to a port that is free on both and run `resolute daemon restart`.",
                    network.address, network.address
                );
                log.error(&format!("dashboard: {said}"));
                home_unfound_because(Some(said));
                home_retried = Some(network.address);
            }
        }
    }
    super::carried::let_the_handed_go();
    super::carried::hold_only(&listeners.iter().collect::<Vec<_>>());
    if let Some(root) = root.as_deref() {
        match super::carried::remember_where(root, &wake) {
            Ok(()) => super::carried::the_restart_came_back(root),
            Err(why) => log.error(&format!("dashboard: where it listens was not recorded, so a restart that cannot carry its listener may not come back on port {port}: {why}")),
        }
    }
    let launched = launch_of(port, surface.as_ref());
    let stop = Arc::new(AtomicBool::new(false));
    let start_accepting = {
        let stop = stop.clone();
        let log = log.clone();
        let surface = surface.clone();
        let reachable = reachable.clone();
        let tls = tls.clone();
        let fingerprint = fingerprint.clone();
        let bind = bind.to_string();
        move |listener: TcpListener| -> Result<(), String> {
            let flag = stop.clone();
            let log = log.clone();
            let surface = surface.clone();
            let admits = reachable.clone();
            let open = Arc::new(Places::default());
            let on_the_network = listener.local_addr().is_ok_and(|at| !at.ip().is_loopback());
            let secured = tls.clone().zip(fingerprint.clone()).map(|(config, fingerprint)| Secured { config, fingerprint }).filter(|_| on_the_network || bind_is_loopback(&bind));
            std::thread::Builder::new()
                .name("dashboard-http".to_string())
                .spawn(move || accept_on(listener, &flag, &open, &log, surface.as_ref(), &admits, secured.as_ref()))
                .map(|_| ())
                .map_err(|err| format!("the dashboard listener did not start: {err}"))
        }
    };
    for listener in listeners {
        start_accepting(listener)?;
    }
    let wake = Arc::new(std::sync::Mutex::new(wake));
    if let Some(address) = home_retried {
        bind_the_home_address_once_it_is_free(address, port, stop.clone(), wake.clone(), log.clone(), fingerprint.is_none(), start_accepting);
    }
    publish(Live {
        bind: bind.to_string(),
        port,
        how,
        launch: launched,
        home,
        fingerprint: fingerprint.clone(),
        reissued: identity.and_then(|identity| identity.reissued.clone()),
    });
    Ok(Server {
        stop,
        wake,
        bind: bind.to_string(),
        port,
        home,
        fingerprint,
    })
}

const HOME_BIND_RETRY: std::time::Duration = std::time::Duration::from_secs(2);

fn bind_the_home_address_once_it_is_free(
    address: IpAddr,
    port: u16,
    stop: Arc<AtomicBool>,
    wake: Arc<std::sync::Mutex<Vec<std::net::SocketAddr>>>,
    log: Arc<DaemonLog>,
    plain: bool,
    start_accepting: impl Fn(TcpListener) -> Result<(), String> + Send + 'static,
) {
    let told = log.clone();
    let spawned = std::thread::Builder::new().name("dashboard-home-retry".to_string()).spawn(move || {
        let step = std::time::Duration::from_millis(100);
        loop {
            let mut waited = std::time::Duration::ZERO;
            while waited < HOME_BIND_RETRY {
                if stop.load(Ordering::SeqCst) { return; }
                std::thread::sleep(step);
                waited += step;
            }
            let Ok(listener) = TcpListener::bind((address, port)) else { continue };
            let Ok(at) = listener.local_addr() else { continue };
            {
                let mut waking = wake.lock().unwrap_or_else(|e| e.into_inner());
                if stop.load(Ordering::SeqCst) { return; }
                waking.push(at);
            }
            super::carried::hold_for_the_restart(&listener);
            if let Err(why) = start_accepting(listener) {
                log.error(&format!("dashboard: the home-network address {address} came free on port {port}, but {why}; the dashboard still listens on this machine only until `resolute daemon restart`."));
                home_unfound_because(Some(format!("the home-network address {address} came free on port {port}, but {why}. Run `resolute daemon restart`.")));
                return;
            }
            if let Ok(mut held) = LIVE.write()
                && let Some(live) = held.as_mut().filter(|live| live.port == port)
            {
                live.home = Some(address);
            }
            home_unfound_because(None);
            log.write(&format!("dashboard: the home-network address {address} is free again on port {port}, so the dashboard now listens there too; no restart was needed."));
            if plain && let Some(notice) = on_the_wire(&address.to_string()) {
                log.write(&format!("dashboard: {notice}"));
            }
            return;
        }
    });
    if let Err(why) = spawned {
        told.error(&format!("dashboard: the home-network address {address} is not retried ({why}); run `resolute daemon restart` once port {port} is free there."));
    }
}

#[derive(Clone)]
struct Secured {
    config: Arc<rustls::ServerConfig>,
    fingerprint: String,
}

fn accept_on(
    listener: TcpListener,
    flag: &AtomicBool,
    open: &Arc<Places>,
    log: &Arc<DaemonLog>,
    surface: Option<&Arc<super::browser::Surface>>,
    admits: &Reachable,
    secured: Option<&Secured>,
) {
    let mut refusals = super::accept::Refusals::on("the dashboard");
    for incoming in listener.incoming() {
        if flag.load(Ordering::SeqCst) {
            break;
        }
        let stream = match incoming {
            Ok(stream) => {
                if let Some(again) = refusals.took_one() {
                    log.write(&again);
                }
                stream
            }
            Err(err) => {
                let (pause, tell) = refusals.accept_failed(&err);
                if let Some(said) = tell {
                    log.error(&said);
                }
                std::thread::sleep(pause);
                continue;
            }
        };
        let counted = match open.take(stream.peer_addr().ok().map(|peer| peer.ip())) {
            Ok(counted) => counted,
            Err(why) => {
                match secured {
                    Some(_) => drop(stream),
                    None => refuse_while_full(stream, why),
                }
                continue;
            }
        };
        let held = log.clone();
        let served = surface.cloned();
        let here = admits.clone();
        let secured = secured.cloned();
        let spawned = std::thread::Builder::new()
            .name("dashboard-request".to_string())
            .spawn(move || {
                let _counted = counted;
                if !the_first_bytes_arrive(&stream) { return }
                let Some((mut conn, plain_on_tls)) = arrived_over(stream, secured.as_ref().map(|secured| &secured.config)) else { return };
                handle_connection(&mut conn, &held, served.as_ref(), &here, secured.as_ref().map(|secured| secured.fingerprint.as_str()), plain_on_tls);
                close_after_answering(conn);
            });
        if let Err(err) = spawned {
            log.error(&format!(
                "dashboard: no thread for a request, so it went unanswered: {err}"
            ));
        }
    }
}

pub const SPEAKS_HTTPS: &str = "This dashboard speaks HTTPS on this port. Open the https:// address \
     `resolute dashboard` prints; the browser warns about the machine's own certificate the first \
     time, and the fingerprint it shows should match the one printed there.";

fn arrived_over(stream: TcpStream, tls: Option<&Arc<rustls::ServerConfig>>) -> Option<(Conn, bool)> {
    let Some(config) = tls else { return Some((Conn::Plain(stream), false)) };
    let deadline = Instant::now() + REQUEST_DEADLINE;
    match super::dashboard_tls::sniff(stream, config, deadline) {
        super::dashboard_tls::Arrived::Tls(conn) => Some((conn, false)),
        super::dashboard_tls::Arrived::Gone => None,
        super::dashboard_tls::Arrived::Plain(stream) => {
            let conn = Conn::Plain(stream);
            let private = device_transport_is_secure(&conn);
            Some((conn, !private))
        }
    }
}

fn revoke_a_token_sent_in_clear(head: &Head, surface: Option<&Arc<super::browser::Surface>>, log: &DaemonLog) {
    let (Some(surface), Some(presented)) = (surface, head.token.as_deref().map(str::trim).filter(|token| !token.is_empty())) else { return };
    if surface.access.find(presented).is_none() {
        return;
    }
    surface.access.forget(presented);
    log.write(
        "dashboard: a page token arrived over plain HTTP on the HTTPS port, so it crossed the network in clear \
         text; it is revoked and opens nothing now. The page that held it signs in again at the https address \
         `resolute dashboard` prints.",
    );
}

fn send_to_https(conn: &mut Conn, head: &Head, reachable: &Reachable) {
    let port = conn.local_addr().map(|at| at.port()).unwrap_or_default();
    let Some(name) = head.host.as_deref().filter(|host| reachable.admits_host(host)).and_then(authority_name) else {
        refused_json(conn, 403, "Forbidden", SPEAKS_HTTPS);
        return;
    };
    let authority = match name.parse::<IpAddr>() {
        Ok(IpAddr::V6(address)) => format!("[{address}]"),
        _ => name.to_string(),
    };
    let location = format!("https://{authority}:{port}/");
    let body = format!("{SPEAKS_HTTPS} It is at {location}\n");
    let _ = conn.write_all(
        format!(
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: {location}\r\nContent-Type: text/plain; charset=utf-8\r\n\
             Content-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    );
}

struct Head {
    method: String,
    path: String,
    host: Option<String>,
    origin: Option<String>,
    upgrade: bool,
    token: Option<String>,
    challenge: Option<String>,
    device_authorization: Option<String>,
    content_length: usize,
    framing: Option<&'static str>,
    body_already_read: Vec<u8>,
    proxied: bool,
    declared_proxy: bool,
}

fn the_address_signed_in_from(stream: &Conn) -> String {
    stream.peer_addr().map(|addr| addr.ip().to_string()).unwrap_or_default()
}

fn from_home(head: &Head, stream: &Conn) -> bool {
    !head.proxied && stream.peer_addr().is_ok_and(|addr| home_by_peer_and_host(addr.ip(), head.host.as_deref(), &super::home_network::the_boxs_own_subnets()))
}

fn home_by_peer_and_host(peer: IpAddr, host: Option<&str>, subnets: &[(IpAddr, IpAddr)]) -> bool {
    super::home_network::is_home(peer, subnets) && (peer.is_loopback() || !host.is_some_and(host_is_loopback))
}

fn the_peer_if_not_proxied(head: &Head, stream: &Conn) -> Option<std::net::IpAddr> {
    (!head.proxied).then(|| stream.peer_addr().ok().map(|addr| addr.ip())).flatten()
}

const PROXY_HEADERS: [&str; 13] = [
    "x-forwarded-for", "forwarded", "x-real-ip", "x-forwarded-proto", "x-forwarded-host", "x-forwarded-port",
    "x-forwarded-server", "x-original-forwarded-for", "via", "true-client-ip", "cf-connecting-ip", "x-client-ip",
    "x-cluster-client-ip",
];

pub const CHUNKED_UNREAD: &str = "This daemon reads a request whose length is \
     given by `Content-Length`. It does not implement `Transfer-Encoding`, so it \
     will not guess at where this request ends.";

pub const TWO_LENGTHS: &str = "That request carries more than one \
     `Content-Length`, so where it ends can be read two ways. Send one.";

pub const LENGTH_NOT_A_NUMBER: &str = "That request's `Content-Length` is not a \
     number, so where it ends cannot be read. Send its length in bytes.";

pub const UNREADABLE_REQUEST: &str = "The daemon could not read that request off \
     the wire, so nothing was done with it.";

pub const MAX_BODY_BYTES: usize = 1024 * 1024;

const LEFT_UNREAD_DRAINS_FOR: Duration = Duration::from_secs(1);
pub const MAX_ATTACHMENT_BYTES: usize = 480 * 1024;

fn breathe(stream: &Conn, deadline: Instant) -> Option<()> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return None;
    }
    stream.tcp_socket().set_read_timeout(Some(left)).ok()
}

enum HeadRead {
    Read(Head),
    Silent,
    Unreadable,
    DeviceUnreadable(Option<String>),
}

impl HeadRead {
    fn of(buffer: &[u8]) -> HeadRead {
        match buffer.is_empty() {
            true => HeadRead::Silent,
            false if buffer.starts_with(b"POST /device/") || buffer.starts_with(b"GET /device/") => HeadRead::DeviceUnreadable(std::str::from_utf8(buffer).ok().and_then(|text| text.lines().filter_map(|line|line.split_once(':')).find(|(name,_)|name.eq_ignore_ascii_case("authorization")).map(|(_,value)|value.trim().to_string()))),
            false => HeadRead::Unreadable,
        }
    }
}

fn read_head(stream: &mut Conn, deadline: Instant) -> HeadRead {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 2048];
    loop {
        if breathe(stream, deadline).is_none() {
            return HeadRead::of(&buffer);
        }
        let Ok(read) = stream.read(&mut chunk) else {
            return HeadRead::of(&buffer);
        };
        if read == 0 {
            return HeadRead::of(&buffer);
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.len() > MAX_HEAD_BYTES {
            return HeadRead::of(&buffer);
        }
        let mut headers = [httparse::EMPTY_HEADER; 32];
        let mut request = httparse::Request::new(&mut headers);
        let Ok(parsed) = request.parse(&buffer) else {
            return HeadRead::of(&buffer);
        };
        match parsed {
            httparse::Status::Complete(head_len) => {
                let (Some(method), Some(path)) = (request.method, request.path) else {
                    return HeadRead::of(&buffer);
                };
                let mut head = Head {
                    method: method.to_string(),
                    path: path.to_string(),
                    host: None,
                    origin: None,
                    upgrade: false,
                    token: None,
                    challenge: None,
                    device_authorization: None,
                    content_length: 0,
                    framing: None,
                    body_already_read: buffer[head_len..].to_vec(),
                    proxied: false,
                    declared_proxy: false,
                };
                let mut lengths = 0usize;
                for header in request.headers.iter() {
                    let value = std::str::from_utf8(header.value).ok().map(str::to_string);
                    if header.name.eq_ignore_ascii_case("host") {
                        if head.host.is_some() { return HeadRead::of(&buffer); }
                        head.host = value;
                    } else if header.name.eq_ignore_ascii_case("authorization") {
                        if head.device_authorization.is_some() { return HeadRead::of(&buffer); }
                        head.device_authorization = value;
                    } else if header.name.eq_ignore_ascii_case("origin") {
                        head.origin = value;
                    } else if header.name.eq_ignore_ascii_case(super::page_identity::CHALLENGE_HEADER) {
                        head.challenge = value;
                    } else if header
                        .name
                        .eq_ignore_ascii_case(super::browser::TOKEN_HEADER)
                    {
                        head.token = value;
                    } else if header.name.eq_ignore_ascii_case("transfer-encoding") {
                        head.framing = Some(CHUNKED_UNREAD);
                    } else if header.name.eq_ignore_ascii_case("content-length") {
                        lengths += 1;
                        if lengths > 1 {
                            head.framing = Some(TWO_LENGTHS);
                        }
                        match value.as_deref().and_then(|said| said.trim().parse::<usize>().ok()) {
                            Some(length) => head.content_length = length,
                            None => {
                                head.content_length = 0;
                                head.framing.get_or_insert(LENGTH_NOT_A_NUMBER);
                            }
                        }
                    } else if PROXY_HEADERS.iter().any(|named| header.name.eq_ignore_ascii_case(named)) {
                        head.proxied = true;
                    } else if header.name.eq_ignore_ascii_case("upgrade") {
                        head.upgrade = value
                            .as_deref()
                            .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
                    }
                }
                return HeadRead::Read(head);
            }
            httparse::Status::Partial => continue,
        }
    }
}

fn read_bytes(stream: &mut Conn, head: &Head, deadline: Instant, ceiling: usize) -> Option<Vec<u8>> {
    if head.content_length > ceiling {
        return None;
    }
    let mut body = head.body_already_read.clone();
    body.truncate(head.content_length);
    while body.len() < head.content_length {
        let mut chunk = [0u8; 4096];
        breathe(stream, deadline)?;
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            return None;
        }
        body.extend_from_slice(&chunk[..read]);
        body.truncate(head.content_length);
    }
    Some(body)
}

fn read_body(stream: &mut Conn, head: &Head, deadline: Instant) -> Option<String> {
    String::from_utf8(read_bytes(stream, head, deadline, MAX_BODY_BYTES)?).ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Hello,
    Call,
    Stream,
    Bye,
    Pair,
    PairWait,
    Devices,
    Certificate,
    File,
    Upload,
}

pub const API_PREFIX: &str = "/api/";

impl Route {
    pub fn as_str(self) -> &'static str {
        match self {
            Route::Hello => "/api/hello",
            Route::Call => "/api/call",
            Route::Stream => "/api/stream",
            Route::Bye => "/api/bye",
            Route::Pair => "/api/pair",
            Route::PairWait => "/api/pair/wait",
            Route::Devices => "/api/devices",
            Route::Certificate => "/api/certificate",
            Route::File => "/api/file",
            Route::Upload => "/api/upload",
        }
    }

    pub fn method(self) -> &'static str {
        match self {
            Route::Stream | Route::Certificate | Route::File => "GET",
            Route::Upload | Route::Hello | Route::Call | Route::Bye | Route::Pair | Route::PairWait | Route::Devices => "POST",
        }
    }

    pub fn needs_a_token(self) -> bool {
        !matches!(self, Route::Hello | Route::Pair | Route::PairWait | Route::Certificate)
    }

    fn of(path: &str) -> Option<Route> {
        ROUTES.iter().copied().find(|route| route.as_str() == path)
    }
}

pub static ROUTES: &[Route] = &[
    Route::Hello,
    Route::Call,
    Route::Stream,
    Route::Bye,
    Route::Pair,
    Route::PairWait,
    Route::Devices,
    Route::Certificate,
    Route::File,
    Route::Upload,
];

pub enum Verdict {
    Serve(&'static Asset),
    Answer(Route),
    NotFound,
    RefusedHost,
    RefusedOrigin,
    RefusedMethod(&'static str),
}

pub fn decide(
    method: &str,
    path: &str,
    host: Option<&str>,
    origin: Option<&str>,
    upgrade: bool,
) -> Verdict {
    decide_for(&Reachable::default(), method, path, host, origin, upgrade)
}

fn a_loopback_origin_names_this_listener(origin: &str, host: &str, listening: Option<u16>, behind_a_proxy: bool, secure: bool) -> bool {
    let Some(authority) = origin_authority(origin) else { return false };
    let scheme = if secure { "https://" } else { "http://" };
    let named_scheme = origin.trim().to_ascii_lowercase().starts_with(scheme);
    let origin_default = if origin.trim().to_ascii_lowercase().starts_with("https://") { "443" } else { "80" };
    let port_of = |authority: &str, default: &str| -> String {
        match authority.rsplit_once(':') {
            Some((before, port)) if !before.ends_with(':') && (before.ends_with(']') || !before.contains(':')) => port.to_string(),
            _ => default.to_string(),
        }
    };
    let named_by_its_address = host_is_loopback(authority)
        || (!behind_a_proxy && authority_name(authority).is_some_and(|name| name.parse::<IpAddr>().is_ok()));
    let same_port = match listening {
        Some(port) if named_by_its_address => port_of(authority, origin_default) == port.to_string(),
        _ => port_of(authority, origin_default) == port_of(host, origin_default),
    };
    if !host_is_loopback(authority) {
        return (named_scheme || !secure) && same_port;
    }
    named_scheme && same_port
}

const ORIGIN_NEEDED: &str = "Refused: this request needs an Origin header naming this dashboard. Open the dashboard at the address printed by the daemon and retry from that page; an HTTP client must send the dashboard's scheme, host and port in the Origin header, without a path or fragment.";

const HOST_NOT_SERVED: &str = "Refused: this page reached the dashboard by a name it does not answer to, which keeps a page elsewhere from borrowing it. Open the dashboard at the address `resolute dashboard` prints, or add the name you used to `dashboard.served_as`. The manual explains this under \"The web dashboard\".";

const HOST_REWRITTEN_BY_A_FRONT: &str = "Refused: this page's Origin names one address and the Host this request carried names another port or a loopback address, which is what a TLS front before the dashboard sends when it does not pass the browser's Host through. Have the front pass it: `proxy_set_header Host $http_host;` for nginx, `ProxyPreserveHost On` for Apache, and keep the name in `dashboard.served_as`. The manual explains this under \"The web dashboard\".";

const TLS_FRONT_ON_LOOPBACK: &str = "Refused: this page reached the dashboard over https at a loopback address, which is a TLS front on this machine rather than the dashboard itself, so its Origin is not the dashboard's. Reach a TLS front by a name: add that name to `dashboard.served_as` and open the page at it. The manual explains this under \"The web dashboard\".";

const ORIGIN_NAMES_ANOTHER_LISTENER: &str = "Refused: this page's Origin names a loopback or numeric address on a port this dashboard does not listen on, which is what a page sends when something else answered at its address and passed the request on. Open the dashboard at the address `resolute dashboard` prints; an ssh tunnel forwards the same port the printed link names, and a front reached by a name keeps that name in `dashboard.served_as`. The manual explains this under \"The web dashboard\".";

fn origin_refusal_at(reachable: &Reachable, origin: Option<&str>, host: Option<&str>, listening: Option<u16>) -> &'static str {
    let elsewhere = listening.is_some_and(|port| {
        origin.is_some_and(|origin| {
            reachable.admits_origin(origin)
                && !a_loopback_origin_names_this_listener(origin, host.unwrap_or_default(), Some(port), reachable.behind_a_proxy, false)
                && a_loopback_origin_names_this_listener(origin, host.unwrap_or_default(), None, reachable.behind_a_proxy, false)
        })
    });
    if elsewhere { ORIGIN_NAMES_ANOTHER_LISTENER } else { origin_refusal(reachable, origin, host) }
}

fn origin_refusal(reachable: &Reachable, origin: Option<&str>, host: Option<&str>) -> &'static str {
    let fronted = origin.is_some_and(|origin| {
        origin.trim().to_ascii_lowercase().starts_with("https://") && origin_authority(origin).is_some_and(host_is_loopback)
    });
    let host_rewritten = match (origin.and_then(origin_authority), host) {
        (Some(authority), Some(host)) if !host_is_loopback(authority) && reachable.admits_host(authority) => {
            let origin_default = if origin.is_some_and(|origin| origin.trim().to_ascii_lowercase().starts_with("https://")) { "443" } else { "80" };
            let port_of = |named: &str| match named.rsplit_once(':') {
                Some((before, port)) if !before.ends_with(':') && (before.ends_with(']') || !before.contains(':')) => port.to_string(),
                _ => origin_default.to_string(),
            };
            host_is_loopback(host) || port_of(authority) != port_of(host)
        }
        _ => false,
    };
    if fronted { TLS_FRONT_ON_LOOPBACK } else if host_rewritten { HOST_REWRITTEN_BY_A_FRONT } else { ORIGIN_NEEDED }
}

fn requires_origin(method: &str, path: &str, upgrade: bool) -> bool {
    upgrade || (method.eq_ignore_ascii_case("POST") && path.starts_with(API_PREFIX))
}

pub fn decide_for(
    reachable: &Reachable,
    method: &str,
    path: &str,
    host: Option<&str>,
    origin: Option<&str>,
    upgrade: bool,
) -> Verdict {
    decide_over(reachable, false, method, path, host, origin, upgrade)
}

pub fn decide_over(
    reachable: &Reachable,
    secure: bool,
    method: &str,
    path: &str,
    host: Option<&str>,
    origin: Option<&str>,
    upgrade: bool,
) -> Verdict {
    decide_at(reachable, secure, None, method, path, host, origin, upgrade)
}

#[allow(clippy::too_many_arguments)]
pub fn decide_at(
    reachable: &Reachable,
    secure: bool,
    listening: Option<u16>,
    method: &str,
    path: &str,
    host: Option<&str>,
    origin: Option<&str>,
    upgrade: bool,
) -> Verdict {
    match host {
        Some(host) if reachable.admits_host(host) => {}
        _ => return Verdict::RefusedHost,
    }
    let named = path.split('?').next().unwrap_or(path);
    let same_listener = |origin: &str| a_loopback_origin_names_this_listener(origin, host.unwrap_or_default(), listening, reachable.behind_a_proxy, secure);
    if requires_origin(method, named, upgrade) {
        match origin {
            Some(origin) if reachable.admits_origin(origin) && same_listener(origin) => {}
            _ => return Verdict::RefusedOrigin,
        }
    } else if let Some(origin) = origin
        && !(reachable.admits_origin(origin) && same_listener(origin)) {
            return Verdict::RefusedOrigin;
        }
    if named.starts_with(API_PREFIX) {
        return match Route::of(named) {
            Some(route) if method.eq_ignore_ascii_case(route.method()) => Verdict::Answer(route),
            Some(route) => Verdict::RefusedMethod(route.method()),
            None => Verdict::NotFound,
        };
    }
    if !method.eq_ignore_ascii_case("GET") && !method.eq_ignore_ascii_case("HEAD") {
        return Verdict::RefusedMethod("GET, HEAD");
    }
    match asset_for(path) {
        Some(asset) => Verdict::Serve(asset),
        None => Verdict::NotFound,
    }
}

const LOGGED_HEADER_LIMIT: usize = 120;

pub fn for_the_log(value: Option<&str>) -> String {
    match value {
        None => "<no header>".to_string(),
        Some(value) if value.len() <= LOGGED_HEADER_LIMIT => format!("{value:?}"),
        Some(value) => {
            let mut end = LOGGED_HEADER_LIMIT;
            while end > 0 && !value.is_char_boundary(end) {
                end -= 1;
            }
            format!("{:?} and {} more byte(s)", &value[..end], value.len() - end)
        }
    }
}

fn close_after_answering(mut stream: Conn) {
    let _ = stream.flush();
    let _ = stream.finish_writing();
    let until = Instant::now() + LEFT_UNREAD_DRAINS_FOR;
    let mut unread = [0u8; 4096];
    let mut drained = 0;
    while drained <= MAX_BODY_BYTES {
        let Some(left) = until.checked_duration_since(Instant::now()).filter(|left| !left.is_zero()) else { break };
        if stream.tcp_socket().set_read_timeout(Some(left)).is_err() {
            break;
        }
        match stream.read_raw(&mut unread) {
            Ok(0) | Err(_) => break,
            Ok(read) => drained += read,
        }
    }
}

fn handle_connection(
    stream: &mut Conn,
    log: &DaemonLog,
    surface: Option<&Arc<super::browser::Surface>>,
    reachable: &Reachable,
    certificate: Option<&str>,
    plain_on_tls: bool,
) {
    let deadline = Instant::now() + REQUEST_DEADLINE;
    let mut head = match read_head(stream, deadline) {
        HeadRead::Read(head) => head,
        HeadRead::Silent => return,
        HeadRead::DeviceUnreadable(authorization) => {
            let (code,message)=match device_transport_is_secure(stream) {true=>("bad_request","The device request head is incomplete or unreadable."),false=>("not_allowed",DEVICE_TRANSPORT_REFUSED)};
            let reply=match surface {Some(surface)=>super::device_door::with_device_source(false,||super::device_door::refuse(surface.registry.home(),authorization.as_deref(),code,message)),None=>super::device_door::failure(code,message)};
            as_json(stream,reply.0,"Device Reply",&reply.1);
            return;
        }
        HeadRead::Unreadable => {
            log.refused_request();
            refused_json(stream, 400, "Bad Request", UNREADABLE_REQUEST);
            let _ = stream.flush();
            return;
        }
    };
    if reachable.behind_a_proxy {
        head.proxied = true;
        head.declared_proxy = true;
    }
    if plain_on_tls && !head.path.starts_with("/device/") {
        revoke_a_token_sent_in_clear(&head, surface, log);
        send_to_https(stream, &head, reachable);
        return;
    }
    if head.path.starts_with("/device/") {
        device_connection(stream, &head, surface, reachable, deadline);
        let _ = stream.flush();
        return;
    }
    if let Some(why) = head.framing {
        log.write(&format!(
            "dashboard: refused a request whose framing it does not read: {}",
            for_the_log(Some(&head.path))
        ));
        refused_json(stream, 400, "Bad Request", why);
        let _ = stream.flush();
        return;
    }
    let verdict = decide_at(
        reachable,
        stream.is_tls(),
        stream.local_addr().ok().map(|at| at.port()),
        &head.method,
        &head.path,
        head.host.as_deref(),
        head.origin.as_deref(),
        head.upgrade,
    );
    match verdict {
        Verdict::Serve(asset) => {
            let body = if head.method.eq_ignore_ascii_case("HEAD") {
                &[][..]
            } else {
                asset.bytes
            };
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\n\
                 Cache-Control: no-cache\r\nX-Content-Type-Options: nosniff\r\n{KEPT_TO_ITSELF}Connection: close\r\n\r\n",
                asset.content_type,
                asset.bytes.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(body);
        }
        Verdict::RefusedHost => {
            log.write(&format!(
                "dashboard: refused a request whose Host was {}",
                for_the_log(head.host.as_deref())
            ));
            refused_json(stream, 403, "Forbidden", HOST_NOT_SERVED);
        }
        Verdict::RefusedOrigin => {
            log.write(&format!(
                "dashboard: refused a request whose Origin was {}",
                for_the_log(head.origin.as_deref())
            ));
            if requires_origin(&head.method, &head.path, head.upgrade) {
                refused_json(stream, 403, "Forbidden", origin_refusal_at(reachable, head.origin.as_deref(), head.host.as_deref(), stream.local_addr().ok().map(|at| at.port())));
            } else {
                refuse(stream, 403, "Forbidden");
            }
        }
        Verdict::RefusedMethod(allowed) => {
            let _ = stream.write_all(format!("HTTP/1.1 405 Method Not Allowed\r\nAllow: {allowed}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes());
        }
        Verdict::NotFound => refuse(stream, 404, "Not Found"),
        Verdict::Answer(Route::Certificate) => as_json(stream, 200, "OK", &serde_json::json!({ "fingerprint": certificate, "algorithm": "SHA-256" })),
        Verdict::Answer(route) => answer(stream, &head, route, surface, log, deadline, reachable.behind_a_proxy),
    }
    let _ = stream.flush();
}

fn file_transfer(stream: &mut Conn, head: &Head, route: Route, surface: &super::browser::Surface, browser: &Arc<super::browser::Browser>, deadline: Instant) {
    let needed = if route == Route::Upload { super::levels::Level::Write } else { super::levels::Level::Read };
    match browser.still_admitted() {
        Ok(true) => {},
        Ok(false) => return refused_json(stream, 401, "Unauthorized", super::devices::NOT_PAIRED),
        Err(why) => return refused_json(stream, 503, "Service Unavailable", &why),
    }
    browser.now_from(the_peer_if_not_proxied(head, stream));
    browser.now_opened_at(head.host.as_deref());
    if browser.suspended_by_a_lockdown(surface.registry.home()) { return refused_json(stream, 403, "Forbidden", super::devices::LOCKED_DOWN); }
    if browser.its_level() < needed { return refused_json(stream, 403, "Forbidden", &browser.refused_saying_why(needed, "transferring a file")); }
    let result = (|| -> Result<(), String> {
        let url = reqwest::Url::parse(&format!("http://localhost{}", head.path)).map_err(|why| why.to_string())?;
        let pairs = url.query_pairs().collect::<Vec<_>>();
        let field = |name: &str| -> Result<String, String> {
            let values = pairs.iter().filter(|(key, _)| key == name).collect::<Vec<_>>();
            if values.len() != 1 || values[0].1.is_empty() { return Err(format!("Supply `{name}` exactly once.")); }
            Ok(values[0].1.to_string())
        };
        let session = field("session")?;
        if session.contains(['/', '\\']) || session.contains("..") { return Err("The session name is invalid.".into()); }
        let layout = crate::storage::Layout::at(surface.registry.home());
        if route == Route::Upload {
            let name = field("name")?;
            super::files::upload_name(&name)?;
            if head.content_length > super::files::MOST_UPLOAD_BYTES { return Err("A file upload carries at most 256 MiB.".into()); }
            if head.content_length as u64 > super::sessionctl::MOST_ATTACHMENT_BYTES_IN_A_SESSION { return Err("This file exceeds the session attachment byte ceiling (32 MiB). Nothing was written.".into()); }
            let bytes = read_bytes(stream, head, deadline, super::files::MOST_UPLOAD_BYTES).ok_or("The file upload was incomplete.")?;
            let kept = super::sessionctl::keep_uploaded_file(&layout, surface.registry.session_file_policy(), &surface.registry, &session, &name, &bytes).map_err(|why| why.told())?;
            browser.record_what_it_did("file.upload", Some(&session), "kept");
            as_json(stream, 200, "OK", &kept);
        } else {
            let offer = field("offer")?;
            let (mut file, name, media_type, length) = super::files::offered_file(surface.registry.home(), &session, &offer)?;
            let name = name.replace(['\\', '"'], "_").replace(|ch: char| ch.is_control() || !ch.is_ascii(), "_");
            let header = format!("HTTP/1.1 200 OK\r\nContent-Type: {media_type}\r\nContent-Disposition: attachment; filename=\"{name}\"\r\nContent-Length: {length}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n");
            stream.write_all(header.as_bytes()).map_err(|why| why.to_string())?;
            let sent = send_what_was_advertised(&mut crate::sandbox::redaction::HeldKeyGuard::around(std::io::Read::take(&mut file, length)), length, |part| {
                breathe(stream, deadline).ok_or("The download deadline elapsed.")?;
                stream.write_all(part).map_err(|why| why.to_string())
            });
            let said = match sent {
                Ok(0) => "sent",
                Ok(_) => "cut_short_by_the_file_shrinking",
                Err(why) if why == crate::sandbox::redaction::HELD_KEY_IN_WHAT_WAS_SENT => "stopped_by_a_held_key",
                Err(_) => "stopped_after_its_headers",
            };
            browser.record_what_it_did("file.download", Some(&session), said);
        }
        Ok(())
    })();
    if let Err(why) = result { refused_json(stream, 400, "Bad Request", &why); }
}

pub const DEVICE_TRANSPORT_REFUSED: &str = "This request is refused by its transport: a device key is accepted only over loopback or a Tailscale, WireGuard or ZeroTier interface, whether or not the listener speaks TLS. The owner sets `dashboard.bind` to such an address and runs `resolute daemon restart`.";

fn device_transport_is_secure(stream:&Conn)->bool {
    let source=stream.peer_addr().ok().map(|peer|peer.ip());
    stream.local_addr().ok().is_some_and(|local|source.is_some_and(|peer|(peer.is_loopback()&&local.ip().is_loopback())||super::home_network::tunnel_peer_is_permitted(local.ip(),peer)))
}

fn device_source_allowed(stream:&Conn,head:&Head,reachable:&Reachable)->bool {
    let verdict=decide_at(reachable,false,stream.local_addr().ok().map(|at|at.port()),"GET","/",head.host.as_deref(),head.origin.as_deref(),head.upgrade);
    let cidrs=if bind_is_loopback(&reachable.bind){["127.0.0.0/8","::1/128"]}else{["0.0.0.0/0","::/0"]};
    let allowed=cidrs.iter().filter_map(|value|super::webhook::Cidr::parse(value).ok()).collect::<Vec<_>>();
    let source=stream.peer_addr().ok().map(|peer|peer.ip());
    !head.proxied&&device_transport_is_secure(stream)&&!matches!(verdict,Verdict::RefusedHost|Verdict::RefusedOrigin)&&source.is_some_and(|peer|super::webhook::source_permitted(&allowed,peer))
}

fn device_connection(stream: &mut Conn, head: &Head, surface: Option<&Arc<super::browser::Surface>>, reachable: &Reachable, deadline: Instant) {
    let at_home=from_home(head,stream);
    super::device_door::with_device_source(at_home,||device_connection_at_source(stream,head,surface,reachable,deadline));
}

fn device_connection_at_source(stream: &mut Conn, head: &Head, surface: Option<&Arc<super::browser::Surface>>, reachable: &Reachable, deadline: Instant) {
    let Some(surface) = surface else { let reply=super::device_door::failure("unavailable","This daemon cannot take device wakes.");as_json(stream,reply.0,"Device Reply",&reply.1);return; };
    let home=surface.registry.home();
    let error=|code: &str,message: &str|super::device_door::refuse(home,head.device_authorization.as_deref(),code,message);
    let reply=if !device_source_allowed(stream,head,reachable) {error("not_allowed",DEVICE_TRANSPORT_REFUSED)}
    else if !from_home(head,stream) && super::devices::locked_down(home) {error("not_allowed","Resolute is locked down; device keys work only from home until it is lifted.")}
    else if let Some(why)=head.framing {error("bad_request",why)}
    else if head.content_length>super::device_door::BODY_MAX {error("too_large","body exceeds 8192 bytes.")}
    else if head.method=="GET"&&head.path.split('?').next()==Some("/device/v1/events") {
        match reqwest::Url::parse(&format!("http://localhost{}",head.path)) {
            Ok(url)=>{
                let pairs=url.query_pairs().collect::<Vec<_>>();
                let duplicate=["contract","after"].into_iter().find(|key|pairs.iter().filter(|pair|pair.0==*key).count()>1);
                if let Some(field)=duplicate {error("bad_request",&format!("{field} must occur once."))}
                else {
                    let value=|key:&str|pairs.iter().find(|pair|pair.0==key).map(|pair|pair.1.as_ref()).unwrap_or_default();
                    super::device_door::events(home,head.device_authorization.as_deref(),value("contract"),if value("after").is_empty(){"0"}else{value("after")},deadline.saturating_duration_since(Instant::now()).min(Duration::from_secs(2)))
                }
            }
            Err(_)=>error("bad_request","query must be a valid URL query."),
        }
    } else {
        match read_body(stream,head,deadline).and_then(|body|serde_json::from_str(&body).ok()) {
            Some(body)=>super::device_door::dispatch(home,&head.method,&head.path,head.device_authorization.as_deref(),body),
            None=>error("bad_request","body must be complete JSON within the request deadline."),
        }
    };
    let _=stream.tcp_socket().set_write_timeout(Some(Duration::from_secs(1)));
    as_json(stream,reply.0,"Device Reply",&reply.1);
}

fn refuses_setting(body: &str) -> Option<String> {
    let request: serde_json::Value = serde_json::from_str(body).ok()?;
    if request["type"] != "setting.set" {
        return None;
    }
    let key = request["key"].as_str()?;
    if key != "model.base_url"
        && !(key.starts_with("providers.") && key.ends_with(".base_url"))
    {
        return None;
    }
    let Some(value) = request["value"].as_str() else {
        return Some(format!("`{key}` requires a text Endpoint value. Nothing was saved."));
    };
    if value.trim().is_empty() {
        return None;
    }
    crate::cli::providers::an_endpoint_this_build_can_call(value)
        .err()
        .map(|why| format!("`{key}`: {why}. Nothing was saved. Change the Endpoint field to an HTTP or HTTPS address this build can call."))
}

fn as_json(stream: &mut Conn, code: u16, reason: &str, body: &serde_json::Value) {
    let signed = super::page_identity::signed_copy(body);
    let rendered = signed.as_ref().unwrap_or(body).to_string();
    let header = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json; charset=utf-8\r\n\
         Content-Length: {}\r\nCache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        rendered.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(rendered.as_bytes());
}

fn refused_json(stream: &mut Conn, code: u16, reason: &str, message: &str) {
    as_json(
        stream,
        code,
        reason,
        &serde_json::json!({ "error": message }),
    );
}

fn refused_for_now(stream: &mut Conn, code: u16, reason: &str, message: &str) {
    as_json(
        stream,
        code,
        reason,
        &serde_json::json!({ "error": message, "again": true }),
    );
}

fn answer(
    stream: &mut Conn,
    head: &Head,
    route: Route,
    surface: Option<&Arc<super::browser::Surface>>,
    log: &DaemonLog,
    deadline: Instant,
    behind_a_proxy: bool,
) {
    let Some(surface) = surface else {
        refused_json(
            stream,
            503,
            "Service Unavailable",
            super::browser::NO_SURFACE,
        );
        return;
    };

    if !route.needs_a_token() {
        return match route {
            Route::Hello => hand_back_a_token(stream, head, surface, log, deadline, behind_a_proxy),
            _ => pairing(stream, head, route, surface, log, deadline),
        };
    }

    let presented = head.token.clone().unwrap_or_default();
    let found = if route == Route::Bye { surface.access.page_to_close(&presented) } else { surface.access.find(&presented) };
    let Some(browser) = found else {
        log.write(&format!(
            "dashboard: refused a request to {} carrying {}",
            route.as_str(),
            if presented.is_empty() {
                "no token"
            } else {
                "a token this daemon did not mint or no longer holds: the page signed out, was taken off, renewed itself, or was opened before the daemon last started"
            }
        ));
        let mut reply = password_status(surface.registry.home(), false, on_this_machine(head, stream), None);
        reply["error"] = serde_json::json!(super::browser::NOT_AUTHORIZED);
        as_json(stream, 401, "Unauthorized", &reply);
        return;
    };
    if !browser.answers_to(&the_address_signed_in_from(stream)) {
        log.write(&format!("dashboard: refused a request to {} carrying a page token from an address other than the one it was given to", route.as_str()));
        refused_json(stream, 401, "Unauthorized", super::browser::NOT_FROM_ITS_ADDRESS);
        return;
    }

    if !matches!(route, Route::Devices | Route::Bye | Route::Hello) && !browser.password_verified() {
        let mut reply = password_status(surface.registry.home(), false, on_this_machine(head, stream), Some(&browser.password_source()));
        reply["error"] = serde_json::json!("The operator must enter the user password to unlock this dashboard.");
        return as_json(stream, 403, "Forbidden", &reply);
    }

    match route {
        Route::Hello => hand_back_a_token(stream, head, surface, log, deadline, behind_a_proxy),
        Route::Certificate => refuse(stream, 404, "Not Found"),
        Route::Bye => {
            surface.let_go(&browser);
            surface.access.forget(&presented);
            as_json(stream, 200, "OK", &serde_json::json!({ "closed": true }));
        }
        Route::File | Route::Upload => file_transfer(stream, head, route, surface, &browser, deadline),
        Route::Call => {
            let Some(body) = read_body(stream, head, deadline) else {
                refused_json(
                    stream,
                    400,
                    "Bad Request",
                    "The daemon could not read the body of that request.",
                );
                return;
            };
            if let Some(why) = refuses_setting(&body) {
                refused_json(stream, 400, "Bad Request", &why);
                return;
            }
            browser.now_at(page_at(head, stream));
            browser.now_from(the_peer_if_not_proxied(head, stream));
            browser.now_opened_at(head.host.as_deref());
            let answered = surface.handle_one_message(&browser, &body);
            as_json(stream, 200, "OK", &answered);
        }
        Route::Stream => {
            browser.now_from(the_peer_if_not_proxied(head, stream));
            browser.now_opened_at(head.host.as_deref());
            if browser.suspended_by_a_lockdown(surface.registry.home()) {
                return refused_json(stream, 403, "Forbidden", super::devices::LOCKED_DOWN);
            }
            stream_to(stream, surface, &browser, &presented)
        }
        Route::Devices => {
            let Some(body) = read_body(stream, head, deadline) else {
                refused_json(stream, 400, "Bad Request", "The daemon could not read the body of that request.");
                return;
            };
            match browser.still_admitted() {
                Ok(true) => {}
                Ok(false) => {
                    surface.access.forget(&presented);
                    return refused_json(stream, 401, "Unauthorized", super::devices::NOT_PAIRED);
                }
                Err(why) => return refused_json(stream, 503, "Service Unavailable", &why),
            }
            let home = surface.registry.home();
            let asked: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
            let field = |name: &str| asked.get(name).and_then(serde_json::Value::as_str).unwrap_or_default().to_string();
            browser.now_from(the_peer_if_not_proxied(head, stream));
            browser.now_opened_at(head.host.as_deref());
            let action = field("action");
            if action == "password_status" {
                let status = password_status(home, browser.password_verified(), on_this_machine(head, stream), Some(&browser.password_source()));
                return as_json(stream, 200, "OK", &status);
            }
            let at_home = from_home(head, stream);
            if super::devices::locked_down(home) && (!at_home || browser.suspended_by_a_lockdown(home)) && action != "lockdown" {
                return refused_json(stream, 403, "Forbidden", super::devices::LOCKED_DOWN);
            }
            if matches!(action.as_str(), "password_setup" | "unlock") {
                let generation_before=super::credentials::password_generation(home);
                let refused = match (action.as_str(), super::credentials::is_set(home), browser.device_id().filter(|_| !browser.authorized_by_launch())) {
                    ("password_setup", true, _) => Some(("password_already_set", super::credentials::already_set(), None)),
                    ("password_setup", false, Some(device)) => Some(("browser_already_paired", super::credentials::a_paired_browser_may_not_choose_the_first_password(&device), Some(device))),
                    _ => None,
                };
                let checked = if let Some((_, message, _)) = &refused {
                    Err(message.clone())
                } else if action == "password_setup" {
                    super::credentials::set_initial_password(home, &field("password"))
                } else {
                    super::credentials::check_sign_in_password(home, &field("password"), &browser.password_source())
                };
                let checked=checked.and_then(|()| {
                    let generation=if action == "password_setup" { super::credentials::password_generation(home) } else { generation_before }?;
                    if action == "password_setup" { super::credentials::check_sign_in_password(home, &field("password"), &browser.password_source())?; }
                    browser.unlock_for_generation(home,&generation)
                });
                return match checked {
                    Ok(()) => {
                        let opened = crate::projects::person::unlock_the_person_key(home, &field("password"));
                        log.write(&format!("dashboard: {}", opened.as_ref().unwrap_or_else(|why| why)));
                        let mut reply = serde_json::json!({"unlocked":true});
                        if let Err(why) = opened {
                            reply["person_key"] = serde_json::json!(why);
                        }
                        let enrolling = Some(field("sign_in_key")).filter(|key| !key.is_empty() && browser.authorized_by_launch() && browser.device_id().is_none());
                        if let Some(id) = enrolling.and_then(|key| the_launch_page_paired(surface, log, &browser, &field("label"), &key, the_peer_if_not_proxied(head, stream))) {
                            reply["device_id"] = serde_json::json!(id);
                        }
                        as_json(stream, 200, "OK", &reply)
                    }
                    Err(message) => {
                        let mut reply = password_status(home, false, on_this_machine(head, stream), Some(&browser.password_source()));
                        reply["message"] = serde_json::json!(message);
                        if let Some((kind, _, device)) = refused {
                            reply["refused"] = serde_json::json!(kind);
                            if let Some(device) = device { reply["device_id"] = serde_json::json!(device); }
                        }
                        as_json(stream, 403, "Forbidden", &reply)
                    }
                };
            }
            if !browser.password_verified() {
                let mut reply = password_status(home, false, on_this_machine(head, stream), Some(&browser.password_source()));
                reply["error"] = serde_json::json!("The operator must enter the user password to unlock this dashboard.");
                return as_json(stream, 403, "Forbidden", &reply);
            }
            let done = match field("action").as_str() {
                "list" => super::devices::the_devices(home).map(|mut listed| {
                    listed["this_page"] = serde_json::json!({
                        "device": browser.device_id(),
                        "level": browser.its_level().as_str(),
                        "locked_to_write": false,
                        "password_set": super::credentials::is_set(home),
                    });
                    listed
                }),
                "password_change" => super::credentials::check_sign_in_password(home, &field("password"), &browser.password_source())
                    .and_then(|()| crate::projects::person::with_the_person_key_rewrapped(home, &field("password"), &field("new_password"), || super::credentials::set_the_password_if_current(home, &field("password"), &field("new_password"))))
                    .map(|person_key| {
                        log.write(&format!("dashboard: {person_key}"));
                        serde_json::json!({"changed":true, "person_key":person_key})
                    }),
                "approve" => super::devices::approve_code(home, &field("code"), super::levels::Level::Admin)
                    .map(|label| serde_json::json!({"paired":label})),
                "level" | "enroll" | "clear" => Err("Device PINs and levels are not supported. Every approved device has full access after entering the user password. The operator can remove a device in Settings > Devices.".into()),
                "revoke" => super::devices::take_off(home, &field("id")).map(|label| {
                    log.write(&format!("dashboard: a signed-in page took the device `{label}` off the list"));
                    serde_json::json!({ "revoked": label })
                }),
                "tiers" | "tier" => Err("Device-type tiers are not supported. The operator selects low or high security for each named smart-home device in Settings > Devices.".into()),
                "lockdown" => super::devices::lock_down(home).map(|_| {
                    surface.access.withdraw_spares_on_lockdown();
                    log.write("dashboard: a signed-in page locked Resolute down");
                    serde_json::json!({ "locked_down": true })
                }),
                "home" => super::devices::set_the_home_device(home, &field("id")).map(|label| {
                    log.write("dashboard: a signed-in page at home chose the home device");
                    serde_json::json!({ "home_device": label })
                }),
                "lift" => super::credentials::check_sign_in_password(
                    home,
                    &field("password"),
                    &browser.password_source(),
                )
                .and_then(|()| super::devices::lift_the_lockdown(home))
                .map(|_| {
                    log.write("dashboard: a signed-in page at home lifted the lockdown");
                    serde_json::json!({ "locked_down": false })
                }),
                other => Err(format!("`{other}` is not something done to devices. The operator can list, approve, revoke, select home, lock down, lift lockdown, or change the user password in Settings > Devices.")),
            };
            if done.is_ok() && field("action") != "list" {
                browser.now_from(the_peer_if_not_proxied(head, stream));
                browser.now_opened_at(head.host.as_deref());
                browser.record_what_it_did(&what_a_device_action_did(&field("action"), done.as_ref().unwrap_or(&serde_json::Value::Null), &field("level")), None, "done");
            }
            match done {
                Ok(answer) => as_json(stream, 200, "OK", &answer),
                Err(why) => refused_json(stream, 400, "Bad Request", &why),
            }
        }
        Route::Pair | Route::PairWait => {}
    }
}

fn what_a_device_action_did(action: &str, answer: &serde_json::Value, level: &str) -> String {
    let named = |field: &str| answer[field].as_str().unwrap_or_default().to_string();
    let level = super::levels::Level::parse(level.trim()).map(|level| level.as_str()).unwrap_or_default();
    match action {
        "approve" => format!("devices approve {}", named("paired")),
        "level" => format!("devices level {} to {level}", named("changed")),
        "revoke" => format!("devices revoke {}", named("revoked")),
        "enroll" => format!("devices enroll {}", named("enrolled")),
        "clear" => format!("devices clear {}", named("cleared")),
        "home" => format!("devices home {}", named("home_device")),
        other => format!("devices {other}"),
    }
}

fn tell_the_others_of_a_new_network(surface: &Arc<super::browser::Surface>, log: &DaemonLog, token: &str, address: std::net::IpAddr) {
    let home = surface.registry.home().to_path_buf();
    let Some(id) = surface.access.find(token).and_then(|browser| browser.device_id()) else {
        return;
    };
    let network = super::devices::network_of(address);
    let Ok(Some(seen)) = super::devices::first_time_on(&home, &id, &network) else {
        return;
    };
    if seen.before.is_empty() {
        return;
    }
    log.write(&format!("dashboard: the device `{}` signed in from a network it was not seen on before", seen.label));
    if let Err(why) = super::device_record::append_an_entry(
        &home,
        &super::device_record::Entry {
            device: &id,
            label: &seen.label,
            level: super::devices::level_of(&home, &id).map(|level| level.as_str()).unwrap_or("read"),
            action: &format!("new network {network}"),
            session_id: None,
            outcome: "seen",
            at_home: network == "home" || network == "this machine",
        },
    ) {
        log.write(&format!("dashboard: the device record did not take the new network for `{}`: {why}", seen.label));
    }
    surface.registry.pages_but_a_devices_own_hear(
        &id,
        &super::protocol::ServerMessage::DeviceSeen { device: id.clone(), label: seen.label, network },
    );
}

fn password_status(home: &std::path::Path, verified: bool, on_this_machine: bool, source: Option<&str>) -> serde_json::Value {
    let held = match source { Some(source) => super::credentials::sign_in_seconds_left_for(home, source), None => super::credentials::sign_in_seconds_left(home) };
    let mut status = match held {
        Ok(seconds) => serde_json::json!({"password_set":super::credentials::is_set(home), "password_required":!verified, "locked_seconds":seconds}),
        Err(message) => serde_json::json!({"password_set":super::credentials::is_set(home), "password_required":true, "locked_seconds":1800, "message":message}),
    };
    status["password_shortest"] = serde_json::json!(super::credentials::SHORTEST);
    if verified || on_this_machine {
        status["reset_command"] = serde_json::json!(super::credentials::reset_command());
    }
    status
}

fn on_this_machine(head: &Head, stream: &Conn) -> bool {
    the_peer_if_not_proxied(head, stream).is_some_and(|peer| peer.to_canonical().is_loopback())
}

fn sign_in_a_device(
    stream: &mut Conn,
    surface: &Arc<super::browser::Surface>,
    log: &DaemonLog,
    exchanged: Result<String, String>,
    address: Option<std::net::IpAddr>,
    from: &str,
) {
    match exchanged {
        Ok(token) => {
            if let Some(page) = surface.access.find(&token) {
                page.answers_to(from);
            }
            if let Some(address) = address {
                tell_the_others_of_a_new_network(surface, log, &token, address);
            }
            tell_a_new_page_what_the_daemon_warns(surface, &token);
            let this_device = surface.access.find(&token).and_then(|browser| browser.device_id());
            let page_source = surface.access.find(&token).map(|browser| browser.password_source());
            let mut answer = password_status(surface.registry.home(), false, address.is_some_and(|peer| peer.to_canonical().is_loopback()), page_source.as_deref());
            answer["token"] = serde_json::json!(token);
            answer["this_device"] = serde_json::json!(this_device);
            answer["launch"] = serde_json::json!(surface.access.spare_launch_token_for(&token));
            as_json(stream, 200, "OK", &answer)
        }
        Err(why) if why == super::devices::NOT_PAIRED || why == super::devices::UNUSED_TOO_LONG => {
            log.write("dashboard: refused a device that is not on the paired list");
            as_json(stream, 403, "Forbidden", &serde_json::json!({ "error": why, "paired": false }))
        }
        Err(why) if why == super::devices::OLD_SECRET_IS_RETIRED || why == super::devices::NOT_SIGNED_BY_THE_DEVICE => {
            log.write("dashboard: refused a sign-in the device's own key did not make");
            as_json(stream, 403, "Forbidden", &serde_json::json!({ "error": why, "paired": false }))
        }
        Err(why) if why == super::browser::HELLO_SPENT => {
            log.write("dashboard: refused a sign-in over a nonce that was spent, lapsed or asked for elsewhere");
            as_json(stream, 403, "Forbidden", &serde_json::json!({ "error": why, "again": true }))
        }
        Err(why) => {
            log.write(&format!("dashboard: a paired device could not sign in for now: {why}"));
            refused_for_now(stream, 503, "Service Unavailable", &why)
        }
    }
}

fn pairing(
    stream: &mut Conn,
    head: &Head,
    route: Route,
    surface: &Arc<super::browser::Surface>,
    log: &DaemonLog,
    deadline: Instant,
) {
    let Some(body) = read_body(stream, head, deadline) else {
        refused_json(stream, 400, "Bad Request", "The daemon could not read the body of that request.");
        return;
    };
    let home = surface.registry.home();
    let asked: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
    let field = |name: &str| asked.get(name).and_then(serde_json::Value::as_str).unwrap_or_default().to_string();
    if route == Route::Pair {
        let peer = stream.peer_addr().map(|addr| addr.ip()).ok();
        if !from_home(head, stream) && super::devices::locked_down(home) {
            return refused_json(stream, 403, "Forbidden", super::devices::LOCKED_DOWN);
        }
        let from = peer.map(|peer| peer.to_string()).unwrap_or_default();
        let asked_with_a_key = super::devices::ask_to_pair(home, &field("label"), &from).and_then(|(pairing, code)| {
            let sign_in_key = field("sign_in_key");
            if !sign_in_key.is_empty() {
                super::devices::a_sign_in_key_for_the_waiting(home, &pairing, &sign_in_key)?;
            }
            Ok((pairing, code))
        });
        return match asked_with_a_key {
            Ok((pairing, code)) => {
                log.write(&format!("dashboard: a device at {from} asked to be paired"));
                as_json(stream, 200, "OK", &serde_json::json!({ "pairing": pairing, "code": code }))
            }
            Err(why) => refused_for_now(stream, 429, "Too Many Requests", &why),
        };
    }
    match super::devices::approval_for(home, &field("pairing")) {
        Ok(None) => as_json(stream, 200, "OK", &serde_json::json!({ "approved": false })),
        Ok(Some(handed)) => match handed.secret() {
            Some(secret) => as_json(stream, 200, "OK", &serde_json::json!({ "approved": true, "device": secret, "device_id": handed.device_id })),
            None => as_json(stream, 200, "OK", &serde_json::json!({ "approved": true, "device_id": handed.device_id })),
        },
        Err(why) if a_pairing_that_is_gone(&why) => refused_json(stream, 410, "Gone", &why),
        Err(why) if super::devices::the_book_was_busy(&why) => refused_for_now(stream, 503, "Service Unavailable", &why),
        Err(why) => refused_json(stream, 500, "Internal Server Error", &why),
    }
}

fn a_pairing_that_is_gone(why: &str) -> bool {
    why == super::devices::NO_LONGER_WAITING || why == super::devices::WITHDRAWN_FOR_A_NEARER_ASKER || why == super::devices::NOT_PAIRED
}

fn page_at(head: &Head, stream: &Conn) -> String {
    format!(
        "page at {} from {}",
        head.origin.as_deref().filter(|origin| !origin.trim().is_empty()).unwrap_or("an unnamed origin"),
        stream.peer_addr().map(|addr| addr.to_string()).unwrap_or_else(|_| "an unknown address".to_string()),
    )
}

fn tell_a_new_page_what_the_daemon_warns(surface: &super::browser::Surface, token: &str) {
    use super::registry::Sink;
    let Some(page) = surface.access.find(token) else {
        return;
    };
    for message in surface.registry.warnings_now() {
        page.outbox().send(&super::protocol::ServerMessage::Notice { message });
    }
}

fn the_launch_page_paired(
    surface: &Arc<super::browser::Surface>,
    log: &DaemonLog,
    page: &super::browser::Browser,
    label: &str,
    sign_in_key: &str,
    address: Option<std::net::IpAddr>,
) -> Option<String> {
    let level = page.its_level();
    match super::devices::pair_a_launch_page(surface.registry.home(), label, level, sign_in_key, address.map(super::devices::network_of)) {
        Ok(id) => {
            page.enroll_launch_device(surface.registry.home(), &id);
            log.write(&format!("dashboard: a page opened from a `resolute dashboard` link was paired as the device `{id}` at {}", level.as_str()));
            Some(id)
        }
        Err(why) => {
            log.write(&format!("dashboard: a page opened from a `resolute dashboard` link was not paired: {why}"));
            None
        }
    }
}

fn refuse_a_hello_for_now(stream: &mut Conn, log: &DaemonLog, source: &str, why: &str) {
    log.write(&format!("dashboard: refused a hello from {source} for now: {why}"));
    refused_for_now(stream, 503, "Service Unavailable", why)
}

fn hand_back_a_token(
    stream: &mut Conn,
    head: &Head,
    surface: &Arc<super::browser::Surface>,
    log: &DaemonLog,
    deadline: Instant,
    behind_a_proxy: bool,
) {
    let Some(body) = read_body(stream, head, deadline) else {
        refused_json(
            stream,
            400,
            "Bad Request",
            "The daemon could not read the body of that request.",
        );
        return;
    };
    let peer = page_at(head, stream);
    let asked: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
    let field = |name: &str| asked.get(name).and_then(serde_json::Value::as_str).map(str::to_string).filter(|text| !text.trim().is_empty());
    let _answering = super::page_identity::answering(surface.registry.home(), head.challenge.as_deref(), head.origin.as_deref().unwrap_or_default(), stream.local_addr().ok(), behind_a_proxy);
    if asked.get(super::page_identity::ONLY_PROVE) == Some(&serde_json::Value::Bool(true)) {
        return as_json(stream, 200, "OK", &serde_json::json!({ "proves": true }));
    }
    let device = super::browser::device_field(&body);
    if device.is_some() || field("device_id").is_some() {
        if !from_home(head, stream) && super::devices::locked_down(surface.registry.home()) {
            return refused_json(stream, 403, "Forbidden", super::devices::LOCKED_DOWN);
        }
        let home = surface.registry.home();
        let origin = head.origin.clone().unwrap_or_default();
        let address = the_peer_if_not_proxied(head, stream);
        let exchanged = match device {
            Some(secret) => match field("sign_in_key") {
                Some(key) => surface.access.exchange_device_enrolling(home, &secret, &key, peer),
                None => surface.access.exchange_device(home, &secret, peer),
            },
            None => {
                let device_id = field("device_id").unwrap_or_default();
                match field("signature") {
                    Some(signature) => surface.access.exchange_signed_hello(home, &device_id, &field("nonce").unwrap_or_default(), &signature, &origin, peer, field("sign_in_key").as_deref()),
                    None => {
                        let source = address.map_or_else(|| super::browser::A_PROXIED_PAGE.to_string(), |address| address.to_string());
                        return match surface.access.hello_for(home, &device_id, &origin, &source) {
                            Ok(nonce) => as_json(stream, 200, "OK", &serde_json::json!({ "nonce": nonce, "expires_in": super::browser::HELLO_LIFETIME.as_secs() })),
                            Err(why) => refuse_a_hello_for_now(stream, log, &source, &why),
                        };
                    }
                }
            }
        };
        return sign_in_a_device(stream, surface, log, exchanged, address, &the_address_signed_in_from(stream));
    }
    let presented = super::browser::launch_field(&body).unwrap_or_default();
    let from = the_address_signed_in_from(stream);
    let enrolling = field("sign_in_key").filter(|_| field("token").is_none());
    if enrolling.as_deref().is_some_and(|key| !super::devices::is_a_sign_in_key(key)) {
        return refused_json(stream, 400, "Bad Request", super::devices::A_SIGN_IN_KEY_IS);
    }
    let exchanged = match surface.access.a_spare_held_for_another_address(&presented, &from) {
        true => Err(super::browser::NOT_FROM_ITS_ADDRESS.to_string()),
        false => match field("token") {
            Some(previous) => surface.access.renew_launch_token(&presented, &previous, peer, &from).map(|(token, old)| {
                surface.let_go(&old);
                token
            }),
            None => surface.access.exchange_launch_token(&presented, peer),
        },
    };
    match exchanged {
        Ok(token) => {
            let page = surface.access.find(&token);
            if let Some(page) = &page {
                page.answers_to(&from);
                page.now_from(the_peer_if_not_proxied(head, stream));
                page.now_opened_at(head.host.as_deref());
            }
            let held_for_the_password = page.as_ref().is_some_and(|page| page.device_id().is_none()) && !super::credentials::is_set(surface.registry.home());
            let paired = match (&page, enrolling) {
                (Some(page), Some(key)) if !held_for_the_password => the_launch_page_paired(surface, log, page, &field("label").unwrap_or_default(), &key, the_peer_if_not_proxied(head, stream)),
                _ => None,
            };
            tell_a_new_page_what_the_daemon_warns(surface, &token);
            let page_source = page.as_ref().map(|page| page.password_source());
            let mut answer = password_status(surface.registry.home(), page.as_ref().is_some_and(|page| page.password_verified()), on_this_machine(head, stream), page_source.as_deref());
            answer["this_device"] = serde_json::json!(page.as_ref().and_then(|page| page.device_id()));
            answer["token"] = serde_json::json!(token);
            answer["launch"] = serde_json::json!(surface.access.spare_launch_token_for(&token));
            if let Some(id) = paired {
                answer["device_id"] = serde_json::json!(id);
            }
            if held_for_the_password {
                answer["pairs_with_the_password"] = serde_json::json!(true);
            }
            as_json(stream, 200, "OK", &answer)
        }
        Err(why) => {
            let stale = why == super::browser::NOT_AUTHORIZED;
            let elsewhere = why == super::browser::NOT_FROM_ITS_ADDRESS;
            let gone = super::browser::a_link_that_is_gone(&why);
            let renewing = field("token").is_some();
            log.write(&format!(
                "dashboard: refused a launch link that {}",
                if presented.is_empty() {
                    "was not in the request at all"
                } else if elsewhere {
                    "a page was given for another address"
                } else if stale && renewing {
                    "a page kept to renew itself, after it said goodbye, was signed out, was locked down or had already renewed"
                } else if why == super::browser::LINK_ALREADY_USED {
                    "was already used to open a page"
                } else if why == super::browser::LINK_LAPSED {
                    "lapsed before it was opened"
                } else if gone {
                    "newer links had pushed out"
                } else if stale {
                    "this daemon has no record of: printed before the daemon last started, changed when it was copied, or used or lapsed too long ago to remember"
                } else {
                    "arrived when this daemon is holding all the pages it will hold"
                }
            ));
            if elsewhere {
                return refused_json(stream, 401, "Unauthorized", why.as_str());
            }
            if gone {
                return refused_json(stream, 403, "Forbidden", why.as_str());
            }
            if !presented.is_empty() && !stale {
                refused_for_now(stream, 403, "Forbidden", why.as_str());
                return;
            }
            let said = if presented.is_empty() {
                super::browser::NO_LINK_AT_ALL.to_string()
            } else if renewing && super::devices::locked_down(surface.registry.home()) && field("token").is_some_and(|token| surface.access.page_to_close(&token).is_some()) {
                format!("{} {}", super::devices::LOCKED_DOWN, super::browser::A_RENEWAL_WITHDRAWN_BY_A_LOCKDOWN)
            } else if renewing {
                super::browser::A_RENEWAL_WITHDRAWN.to_string()
            } else {
                super::browser::LINK_IS_NOT_THIS_DAEMONS.to_string()
            };
            refused_json(stream, 403, "Forbidden", &said);
        }
    }
}

fn stream_to(
    stream: &mut Conn,
    surface: &Arc<super::browser::Surface>,
    browser: &Arc<super::browser::Browser>,
    presented: &str,
) {
    if !browser.claim_the_stream() {
        refused_json(
            stream,
            409,
            "Conflict",
            "This browser already holds an open stream. One page reads one stream, \
             so a second would take messages the first is waiting for.",
        );
        return;
    }
    surface.registry.watch_page_list(browser.outbox());
    let _ = stream.tcp_socket().set_read_timeout(None);
    let _ = stream.tcp_socket().set_write_timeout(Some(super::conn::WRITE_TIMEOUT));
    let header = "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson; charset=utf-8\r\n\
         Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\
         Connection: close\r\n\r\n";
    if stream.write_all(header.as_bytes()).is_err() || stream.flush().is_err() {
        browser.release_the_stream();
        surface.access.disconnected(presented);
        return;
    }
    loop {
        if !browser.password_verified() || browser.still_admitted() != Ok(true) || browser.suspended_by_a_lockdown(surface.registry.home()) { break; }
        let Some(line) = browser.outbox().take_line(LOOK_FOR_THE_PAGE) else {
            break;
        };
        if !browser.password_verified() || browser.still_admitted() != Ok(true) || browser.suspended_by_a_lockdown(surface.registry.home()) { break; }
        if line.is_empty() {
            if the_stream_cannot_go_on(stream) {
                break;
            }
            if stream.write_all(b"\n").is_err() || stream.flush().is_err() {
                break;
            }
            continue;
        }
        if stream.write_all(line.as_bytes()).is_err() || stream.flush().is_err() {
            break;
        }
    }
    browser.release_the_stream();
    surface.let_go(browser);
    if browser.still_admitted() != Ok(true) || browser.suspended_by_a_lockdown(surface.registry.home()) {
        surface.access.forget(presented);
    } else {
        surface.access.disconnected(presented);
    }
}

pub const LOOK_FOR_THE_PAGE: Duration = Duration::from_secs(1);

fn the_stream_cannot_go_on(stream: &Conn) -> bool {
    let stream = stream.tcp_socket();
    if stream.set_nonblocking(true).is_err() {
        return false;
    }
    let mut byte = [0u8; 1];
    let gone = match stream.peek(&mut byte) {
        Ok(0) => true,
        Ok(_) => false,
        Err(err) => err.kind() != std::io::ErrorKind::WouldBlock,
    };
    stream.set_nonblocking(false).is_err() || gone
}

fn refuse(stream: &mut Conn, code: u16, reason: &str) {
    let _ = stream.write_all(
        format!("HTTP/1.1 {code} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .as_bytes(),
    );
}

pub struct Settings {
    pub enabled: bool,
    pub bind: String,
    pub served_as: String,
    pub behind_a_proxy: bool,
    pub remembered_port: Option<u16>,
    pub tls: super::dashboard_tls::Mode,
    pub plain_http_on_the_network: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enabled: true,
            bind: LOOPBACK.to_string(),
            served_as: String::new(),
            behind_a_proxy: false,
            remembered_port: None,
            tls: super::dashboard_tls::Mode::Auto,
            plain_http_on_the_network: false,
        }
    }
}

impl Settings {
    pub fn reachable(&self) -> Reachable {
        Reachable::at(&self.bind, &self.served_as).behind_a_proxy(self.behind_a_proxy)
    }
}

pub fn settings_from(config: Option<&crate::config::Config>) -> Settings {
    let mut settings = Settings::default();
    let Some(config) = config else {
        return settings;
    };
    if let Some(entry) = config.get("dashboard.enabled")
        && let Some(value) = entry.node.as_bool() {
            settings.enabled = value;
        }
    if let Some(entry) = config.get("dashboard.bind")
        && let Some(value) = entry.node.as_str() {
            let value = value.trim();
            if !value.is_empty() {
                settings.bind = value.to_string();
            }
        }
    if let Some(entry) = config.get("dashboard.behind_a_proxy")
        && let Some(value) = entry.node.as_bool() {
            settings.behind_a_proxy = value;
        }
    if let Some(entry) = config.get("dashboard.served_as")
        && let Some(value) = entry.node.as_str() {
            settings.served_as = value.trim().to_string();
        }
    if let Some(entry) = config.get("dashboard.port")
        && let Some(value) = entry.node.as_integer()
            && (0..=65535).contains(&value) {
                settings.remembered_port = Some(value as u16);
            }
    if let Some(entry) = config.get("dashboard.tls")
        && let Some(mode) = entry.node.as_str().and_then(super::dashboard_tls::Mode::from_setting) {
            settings.tls = mode;
        }
    if let Some(entry) = config.get("dashboard.plain_http_on_the_network")
        && let Some(value) = entry.node.as_bool() {
            settings.plain_http_on_the_network = value;
        }
    settings
}

fn on_the_home_network_if_asked(
    reachable: Reachable,
    detected: Result<super::home_address::Found, String>,
    hostname: Option<&str>,
    root: Option<&std::path::Path>,
    log: &DaemonLog,
) -> Reachable {
    if !bind_is_home(&reachable.bind) {
        return reachable;
    }
    match detected {
        Ok(found) => {
            log.write(&format!("dashboard: the home-network address is {} on {}", found.address, found.interface));
            match root.map(|root| super::home_address::remember_the_home_address(root, found.address)) {
                Some(Ok(Some(before))) => log.write(&format!(
                    "dashboard: the home-network address changed from {before} to {}; the link `resolute dashboard` prints now names the new one",
                    found.address
                )),
                Some(Err(why)) => log.error(&format!("dashboard: the home-network address was not recorded, so a change at the next start is not reported: {why}")),
                _ => {}
            }
            let names = super::home_address::admitted_names(found.address, hostname);
            reachable.on_the_home_network(found.address, names)
        }
        Err(why) => {
            let said = super::home_address::not_found_sentence(&why);
            log.error(&format!("dashboard: {said}"));
            home_unfound_because(Some(said));
            reachable
        }
    }
}

pub fn authority_with_port(host: &str, port: u16) -> String {
    format!("{}:{port}", as_url_authority(host))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwnAddress {
    pub address: IpAddr,
    pub passing: bool,
}

pub fn addresses_a_bind_must_name(bind: &str, own: &[OwnAddress]) -> Vec<IpAddr> {
    let staying = own.iter().filter(|held| !held.passing).map(|held| held.address);
    match bind.trim().parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) if ip.is_unspecified() => staying.filter(IpAddr::is_ipv4).collect(),
        Ok(ip) if ip.is_unspecified() => staying.collect(),
        Ok(ip) => vec![ip],
        Err(_) => Vec::new(),
    }
}

pub fn own_addresses_here() -> Vec<OwnAddress> {
    let passing = super::home_network::passing_ipv6_addresses(&std::fs::read_to_string(super::home_network::IPV6_ADDRESS_TABLE).unwrap_or_default());
    super::home_network::the_boxs_own_subnets()
        .into_iter()
        .map(|(address, _)| OwnAddress { address, passing: passing.contains(&address) })
        .collect()
}

pub fn addresses_a_bind_answers_on(bind: &str) -> Vec<IpAddr> {
    addresses_a_bind_must_name(bind, &own_addresses_here())
}

pub fn identity_for(
    settings: &Settings,
    home: &std::path::Path,
    detected: &[IpAddr],
    hostname: Option<&str>,
) -> Result<Option<super::dashboard_tls::Identity>, String> {
    let home_bind = bind_is_home(&settings.bind);
    let listens_as = if home_bind && detected.is_empty() { LOOPBACK } else { settings.bind.as_str() };
    if !super::dashboard_tls::speaks_tls(listens_as, settings.tls, settings.plain_http_on_the_network)? {
        return Ok(None);
    }
    let held: Vec<IpAddr> = own_addresses_here().into_iter().map(|own| own.address).collect();
    let names = super::dashboard_tls::Names::for_listener(if home_bind { "" } else { &settings.bind }, &settings.served_as, detected, hostname).keeping(&held);
    super::dashboard_tls::certificate_for(home, &names).map(Some)
}

pub fn start(
    config: Option<&crate::config::Config>,
    log: Arc<DaemonLog>,
    surface: Option<Arc<super::browser::Surface>>,
) -> Option<Server> {
    let settings = settings_from(config);
    if let Some(surface) = &surface
        && let Err(why) = super::carried::no_dashboard_listens_yet(surface.registry.home())
    {
        log.error(&format!("dashboard: the port an earlier daemon listened on could not be forgotten, so a restart of this daemon may hold that port although this daemon never listened there: {why}. The operator removes {} and repairs permissions in that folder.", surface.registry.home().join(super::carried::LISTENING_FILE).display()));
    }
    if !settings.enabled {
        super::carried::let_the_handed_go();
        super::carried::hold_only(&[]);
        log.write("dashboard: disabled by configuration");
        not_serving_because(Some("the configuration sets `[dashboard] enabled = false`. Set it to true and restart the daemon.".to_string()));
        return None;
    }
    if surface.is_none() {
        log.error(
            "dashboard: not serving. This daemon owns no sessions, so the page would \
             open on a surface with nothing behind it.",
        );
        not_serving_because(Some("this daemon owns no sessions, so the page would open on a surface with nothing behind it.".to_string()));
        return None;
    }
    home_unfound_because(None);
    let root = surface.as_ref().map(|surface| surface.registry.home().to_path_buf());
    if let Some(root) = root.as_deref()
        && let Err(why) = super::page_identity::signing_key(root)
    {
        log.error(&format!("dashboard: {why}; until then hello answers go out unsigned, and a page that pinned this machine refuses them"));
    }
    let reachable = on_the_home_network_if_asked(
        settings.reachable(),
        super::home_address::detect_here(),
        super::home_address::hostname_here().as_deref(),
        root.as_deref(),
        &log,
    );
    let detected = reachable.home.as_ref().map(|network| vec![network.address]).unwrap_or_else(|| addresses_a_bind_answers_on(&settings.bind));
    let hostname = super::home_address::hostname_here();
    let identity = match identity_for(&settings, root.as_deref().unwrap_or(std::path::Path::new("")), &detected, hostname.as_deref()) {
        Ok(identity) => identity,
        Err(err) => {
            log.error(&format!("dashboard did not start: {err}"));
            not_serving_because(Some(err));
            return None;
        }
    };
    if let Some(reissued) = identity.as_ref().and_then(|identity| identity.reissued.as_deref()) {
        log.write(&format!("dashboard: {reissued}"));
    }
    if identity.is_none() && !bind_is_loopback(&settings.bind) && (reachable.home.is_some() || !bind_is_home(&settings.bind)) {
        log.write(&format!("dashboard: {}", super::dashboard_tls::plain_on_the_network_notice(&settings.bind)));
    }
    match serve_secured(
        &reachable,
        identity.as_ref(),
        settings.remembered_port,
        log.clone(),
        surface,
    ) {
        Ok(server) => {
            log.write(&format!("dashboard: serving {}", server.browser_address()));
            if let Some(home) = server.home {
                let (scheme, _) = root.as_deref().map(|root| dashboard_scheme_and_fingerprint(&crate::storage::Layout::at(root.to_path_buf()))).unwrap_or(("http", None));
                log.write(&format!("dashboard: serving the home network at {scheme}://{}/", authority_with_port(&home.to_string(), server.port)));
            }
            not_serving_because(None);
            Some(server)
        }
        Err(err) => {
            log.error(&format!("dashboard did not start: {err}"));
            not_serving_because(Some(err.to_string()));
            None
        }
    }
}


fn send_what_was_advertised(file: &mut impl Read, length: u64, mut send: impl FnMut(&[u8]) -> Result<(), String>) -> Result<u64, String> {
    let mut left = length;
    let mut buffer = [0u8; 65536];
    while left > 0 {
        let read = file.read(&mut buffer[..left.min(65536) as usize]).map_err(|why| why.to_string())?;
        if read == 0 {
            break;
        }
        send(&buffer[..read])?;
        left -= read as u64;
    }
    Ok(left)
}
#[cfg(test)]
mod tests {
    #[test]
    fn the_reset_command_is_said_only_to_this_machine_or_a_verified_page() {
        let home = crate::storage::scratch::root().join(format!("reset-said-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        let away = super::password_status(&home, false, false, None);
        let here = super::password_status(&home, false, true, None);
        let verified = super::password_status(&home, true, false, None);
        let _ = std::fs::remove_dir_all(&home);
        assert!(here["reset_command"].is_string() && verified["reset_command"].is_string(), "the control failed: this machine's page or a verified page was not told how to reset the password: {here} {verified}");
        assert!(away.get("reset_command").is_none(), "an unverified page from away was told the data root and binary path in the reset command: {away}");
    }

    #[test]
    fn one_ipv6_64_is_one_source_and_loopback_is_none() {
        let first: std::net::IpAddr = "2001:db8:1:2::10".parse().unwrap();
        let neighbor: std::net::IpAddr = "2001:db8:1:2:ffff::1".parse().unwrap();
        let elsewhere: std::net::IpAddr = "2001:db8:1:3::10".parse().unwrap();
        assert_eq!(super::source_of(Some(first)), super::source_of(Some(neighbor)), "two addresses of one /64 counted as two sources");
        assert_ne!(super::source_of(Some(first)), super::source_of(Some(elsewhere)), "the control failed: two /64s counted as one source");
        assert_eq!(super::source_of(Some("127.0.0.1".parse().unwrap())), None, "loopback was counted against a source's share");
        assert_eq!(super::source_of(Some("::ffff:127.0.0.1".parse().unwrap())), None, "a mapped loopback was counted against a source's share");
    }

    #[test]
    fn provisional_pages_cannot_transfer_files() {
        let (surface, port, home) = a_door_for_pages("provisional-files", super::Reachable::at("127.0.0.1", ""));
        crate::daemon::credentials::set_the_password(&home, "correct horse battery").unwrap();
        let token = &surface.access.exchange_launch_token("launch", "page".into()).unwrap();
        assert!(!surface.access.find(token).unwrap().password_verified(), "the control failed: the page was unlocked before it gave the password");
        for (method, route) in [("GET", "/api/file?session=s_a&offer=o_a"), ("POST", "/api/upload?session=s_a&name=a.txt")] {
            use std::io::{Read, Write};
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(stream, "{method} {route} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nX-Resolute-Token: {token}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            let mut status = String::new();
            stream.read_to_string(&mut status).unwrap();
            assert!(status.contains("403"), "{route}: {status}");
        }
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn file_transfer_uses_the_session_offer_and_attachment_limits() {
        use std::io::{Read, Write};
        let (surface, port, home) = a_door_for_pages("file-transfer", super::Reachable::at("127.0.0.1", ""));
        let (_, hello) = posted_from([127,0,0,1], port, "/api/hello", None, "", r#"{"launch":"launch"}"#);
        let token = hello["token"].as_str().unwrap();
        surface.access.find(token).unwrap().unlock_this_page();
        let layout = crate::storage::Layout::at(&home);
        std::fs::create_dir_all(layout.session("s_files")).unwrap();
        let upload = |name: &str, token: Option<&str>, body: &str| posted_from([127,0,0,1], port, &format!("/api/upload?session=s_files&name={name}"), token, "", body);
        assert!(upload("a.txt", None, "hello").0.contains("401"));
        let (status, kept) = upload("a.txt", Some(token), "hello");
        assert!(status.contains("200"), "{status} {kept}");
        assert_eq!(std::fs::read(kept["path"].as_str().unwrap()).unwrap(), b"hello");
        assert_eq!(kept["bytes"], 5);
        let raw_upload = |name: &str, announced: usize, bytes: &[u8]| {
            let mut socket = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            socket.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
            write!(socket, "POST /api/upload?session=s_files&name={name} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nX-Resolute-Token: {token}\r\nContent-Type: application/octet-stream\r\nContent-Length: {announced}\r\nConnection: close\r\n\r\n").unwrap();
            socket.write_all(bytes).unwrap();
            let mut answer = String::new();
            socket.read_to_string(&mut answer).unwrap();
            answer
        };
        let binary = vec![0xff; 600 * 1024];
        let answer = raw_upload("raw.bin", binary.len(), &binary);
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        let raw: serde_json::Value = serde_json::from_str(answer.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(std::fs::read(raw["path"].as_str().unwrap()).unwrap(), binary);
        assert!(raw_upload("oversize", super::super::files::MOST_UPLOAD_BYTES + 1, &[]).starts_with("HTTP/1.1 400"));

        assert!(upload("..%2Foutside", Some(token), "bad").0.contains("400"));
        assert!(upload("a%5Cb", Some(token), "bad").0.contains("400"));

        let source = home.join("file.PNG");
        std::fs::write(&source, b"image").unwrap();
        let outcome = crate::tools::exec::run("Offer", &serde_json::json!({"path": source}), &home);
        assert!(outcome.success, "{:?}", outcome.error);
        let fields = outcome.events[0].1.clone();
        let event = crate::events::Event::new(0, crate::events::clock::iso8601(0), "s_files", "file_offer", fields.clone());
        std::fs::write(layout.session_events("s_files"), format!("{}\n", event.to_json())).unwrap();
        let get_with = |session: &str, offer: &str, token: &str| {
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
            write!(stream, "GET /api/file?session={session}&offer={offer} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Resolute-Token: {token}\r\nConnection: close\r\n\r\n").unwrap();
            let mut answer = String::new();
            stream.read_to_string(&mut answer).unwrap();
            answer
        };
        let get = |session: &str, offer: &str| get_with(session, offer, token);
        let offer = fields["offer_id"].as_str().unwrap();
        let answer = get("s_files", offer);
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert!(answer.contains("Content-Type: image/png"));
        assert!(answer.contains("Content-Disposition: attachment; filename=\"file.PNG\""));
        assert!(answer.ends_with("image"));
        for extension in ["html", "xhtml", "svg", "xml", "js", "mjs", "txt"] {
            let active = home.join(format!("active.{extension}"));
            std::fs::write(&active, b"active content").unwrap();
            let offered = crate::tools::exec::run("Offer", &serde_json::json!({"path":active}), &home);
            assert!(offered.success);
            let fields = offered.events[0].1.clone();
            let event = crate::events::Event::new(0, crate::events::clock::iso8601(0), "s_active", "file_offer", fields.clone());
            std::fs::create_dir_all(layout.session("s_active")).unwrap();
            std::fs::write(layout.session_events("s_active"), format!("{}\n", event.to_json())).unwrap();
            let response = get("s_active", fields["offer_id"].as_str().unwrap());
            assert!(response.starts_with("HTTP/1.1 200"), "{response}");
            assert!(response.contains("Content-Type: application/octet-stream"), "{extension}: {response}");
        }

        assert!(get("s_other", offer).starts_with("HTTP/1.1 400"));
        std::fs::remove_file(&source).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", &source).unwrap();
        assert!(get("s_files", offer).starts_with("HTTP/1.1 400"));
        std::fs::remove_file(&source).unwrap();
        std::fs::create_dir(&source).unwrap();
        assert!(get("s_files", offer).starts_with("HTTP/1.1 400"));
        std::fs::remove_dir(&source).unwrap();
        std::fs::write(home.join("other-file"), b"different file").unwrap();
        std::fs::hard_link(home.join("other-file"), &source).unwrap();
        assert!(get("s_files", offer).starts_with("HTTP/1.1 400"));
        let large = vec![0; super::super::sessionctl::MOST_ATTACHMENT_BYTES_IN_A_SESSION as usize];
        assert!(super::super::sessionctl::keep_uploaded_file(&layout, Default::default(), &surface.registry, "s_files", "large", &large).is_err());
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn file_routes_and_only_media_csp_are_available() {
        assert!(matches!(super::decide("POST", "/api/call", Some("localhost"), Some("http://localhost"), false), super::Verdict::Answer(_)));
        for (method, path) in [("GET", "/api/file?session=s_a&offer=o_a"), ("POST", "/api/upload?session=s_a&name=a.bin")] {
            assert!(matches!(super::decide(method, path, Some("localhost"), Some("http://localhost"), false), super::Verdict::Answer(_)), "{path}");
        }
        assert!(super::KEPT_TO_ITSELF.contains("img-src 'self' data: blob:;"));
        assert!(super::KEPT_TO_ITSELF.contains("media-src 'self' blob:;"));
        assert!(super::KEPT_TO_ITSELF.contains("connect-src 'self';"));
    }

    #[test]
    fn unreadable_request_flood_keeps_one_log_line_and_a_single_refusal_is_logged() {
        use std::io::Write;
        let path = crate::storage::scratch::root().join(format!("refusal-flood-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let log = super::DaemonLog::open(&path, false).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        for n in 0..100 {
            let mut client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            client.write_all(b"broken\r\n\r\n").unwrap();
            client.shutdown(std::net::Shutdown::Write).unwrap();
            let (server, _) = listener.accept().unwrap();
            super::handle_connection(&mut super::Conn::Plain(server), &log, None, &super::Reachable::default(), None, false);
            let written = std::fs::read_to_string(&path).unwrap();
            assert_eq!(written.lines().count(), 1, "refusal {n} grew the log within the window");
            assert!(written.contains("refused a request"));
        }
        drop(log);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_page_on_another_loopback_port_or_scheme_is_not_the_dashboard() {
        let reachable = super::Reachable::at("127.0.0.1", "");
        let host = Some("127.0.0.1:38777");
        let decide = |origin: &str| super::decide_for(&reachable, "POST", "/api/hello", host, Some(origin), false);
        for foreign in ["http://127.0.0.1:1", "http://localhost:3000", "https://127.0.0.1:38777", "http://[::1]:8080", "http://127.0.0.1"] {
            assert!(matches!(decide(foreign), super::Verdict::RefusedOrigin), "a page at {foreign} was admitted as the dashboard");
        }
        for own in ["http://127.0.0.1:38777", "http://localhost:38777"] {
            assert!(!matches!(decide(own), super::Verdict::RefusedOrigin | super::Verdict::RefusedHost), "the dashboard's own origin {own} was refused");
        }
    }

    use super::{Bound, PREFERRED_PORT, bind_ascending};
    fn a_surface_at(home: &std::path::Path) -> std::sync::Arc<crate::daemon::browser::Surface> {
        use std::sync::Arc;
        let layout = crate::storage::Layout::at(home);
        let registry = crate::daemon::registry::Registry::new(home.to_path_buf(), crate::daemon::perm::Broker::new());
        let access = Arc::new(crate::daemon::browser::Access::new("launch".into(), crate::daemon::browser::UNREACHED_GRACE).at_home(home));
        Arc::new(crate::daemon::browser::Surface {
            mcp: Arc::new(crate::mcp::listen::Control::new(registry.clone(), layout.clone(), Default::default(), Default::default())),
            stores: Arc::new(crate::storage::stores::Roots::under_home(&layout)),
            registry, access, policy: Default::default(),
        })
    }

    fn hello_naming(port: u16, named: u16) -> String {
        use std::io::{Read, Write};
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
        let body = r#"{"device_id":"d_relayed"}"#;
        write!(stream, "POST /api/hello HTTP/1.1\r\nHost: 127.0.0.1:{named}\r\nOrigin: http://127.0.0.1:{named}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer);
        answer
    }

    #[test]
    fn a_hello_relayed_with_the_origin_of_a_port_this_listener_does_not_hold_is_refused() {
        let (_surface, port, home) = a_door_for_pages("relayed-origin", super::Reachable::at("127.0.0.1", ""));
        let elsewhere = if port == u16::MAX { port - 1 } else { port + 1 };
        let own = hello_naming(port, port);
        assert!(own.starts_with("HTTP/1.1 200") && own.contains("nonce"), "the control failed: a hello naming this listener's own port got no nonce: {own}");
        let relayed = hello_naming(port, elsewhere);
        assert!(relayed.starts_with("HTTP/1.1 403"), "a hello whose Host and Origin both name port {elsewhere}, which this listener on {port} does not hold, was answered, so a relay at the page's old address gets a nonce bound to that page: {relayed}");
        assert!(relayed.contains("does not listen on") && relayed.contains("resolute dashboard"), "the refusal does not say why or how to reach the dashboard: {relayed}");
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn a_live_hello_with_a_challenge_comes_back_signed_for_its_origin() {
        use std::io::{Read, Write};
        let (_surface, port, home) = a_door_for_pages("signed-hello", super::Reachable::at("127.0.0.1", ""));
        let challenge = "5a".repeat(32);
        let ask = |with_challenge: bool| {
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            stream.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
            let body = r#"{"device_id":"d_unknown"}"#;
            let extra = if with_challenge { format!("X-Resolute-Challenge: {challenge}\r\n") } else { String::new() };
            write!(stream, "POST /api/hello HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\n{extra}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            let mut answer = String::new();
            let _ = stream.read_to_string(&mut answer);
            serde_json::from_str::<serde_json::Value>(answer.split("\r\n\r\n").nth(1).unwrap_or_default()).unwrap_or_default()
        };
        let signed = ask(true);
        let nonce = signed["nonce"].as_str().expect("the hello got no nonce").to_string();
        let key: [u8; 32] = crate::daemon::protocol::from_hex(signed["daemon"]["key"].as_str().expect("the answer carries no daemon key")).unwrap().try_into().unwrap();
        let signature: [u8; 64] = crate::daemon::protocol::from_hex(signed["daemon"]["signature"].as_str().expect("the answer carries no signature")).unwrap().try_into().unwrap();
        use ed25519_dalek::Verifier;
        let message = crate::daemon::page_identity::signed_bytes(&challenge, &format!("http://127.0.0.1:{port}"), &format!("nonce {nonce}"));
        assert!(ed25519_dalek::VerifyingKey::from_bytes(&key).unwrap().verify(&message, &ed25519_dalek::Signature::from_bytes(&signature)).is_ok(), "the daemon's signature does not verify over the page's challenge, origin and nonce");
        assert!(ask(false).get("daemon").is_none(), "the control failed: an answer to a hello without a challenge was signed");
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn a_hello_that_only_asks_for_proof_is_answered_signed_and_opens_nothing() {
        use std::io::{Read, Write};
        let (_surface, port, home) = a_door_for_pages("only-prove", super::Reachable::at("127.0.0.1", ""));
        let challenge = "6b".repeat(32);
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
        let body = format!(r#"{{"{}":true}}"#, crate::daemon::page_identity::ONLY_PROVE);
        write!(stream, "POST /api/hello HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nX-Resolute-Challenge: {challenge}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer);
        assert!(answer.starts_with("HTTP/1.1 200"), "a hello that only asks the daemon to prove itself was refused, so a pinned page cannot prove the daemon before it sends its link: {answer}");
        let said: serde_json::Value = serde_json::from_str(answer.split("\r\n\r\n").nth(1).unwrap_or_default()).unwrap();
        assert!(said.get("token").is_none() && said.get("nonce").is_none() && said.get("launch").is_none(), "a hello that carried no credential was given one: {said}");
        let key: [u8; 32] = crate::daemon::protocol::from_hex(said["daemon"]["key"].as_str().expect("the proof carries no daemon key")).unwrap().try_into().unwrap();
        let signature: [u8; 64] = crate::daemon::protocol::from_hex(said["daemon"]["signature"].as_str().expect("the proof carries no signature")).unwrap().try_into().unwrap();
        use ed25519_dalek::Verifier;
        let message = crate::daemon::page_identity::signed_bytes(&challenge, &format!("http://127.0.0.1:{port}"), &crate::daemon::page_identity::outcome_of(&serde_json::json!({ "proves": true })));
        assert!(ed25519_dalek::VerifyingKey::from_bytes(&key).unwrap().verify(&message, &ed25519_dalek::Signature::from_bytes(&signature)).is_ok(), "the proof does not verify over the page's challenge and origin");
        let logged = std::fs::read_to_string(home.join("daemon.log")).unwrap_or_default();
        assert!(!logged.contains("refused a launch link"), "a proof hello was logged as a refused launch link: {logged}");
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn a_save_that_moves_the_dashboard_names_only_the_port_it_moves_to() {
        let live = super::Live { bind: "0.0.0.0".into(), port: 1776, how: Bound::Preferred, launch: None, home: None, fingerprint: None, reissued: None };
        let settings = |port: Option<u16>, bind: &str| super::Settings { remembered_port: port, bind: bind.into(), ..Default::default() };
        assert_eq!(super::where_the_next_start_serves(&live, &settings(None, "0.0.0.0")), None, "the control failed: a restart that keeps the port sent the page elsewhere");
        assert_eq!(super::where_the_next_start_serves(&live, &settings(Some(1776), "0.0.0.0")), None);
        assert_eq!(super::where_the_next_start_serves(&live, &settings(Some(1790), "0.0.0.0")), Some((1776, 1790)), "a saved dashboard.port did not tell the page which port the dashboard moves to");
        assert_eq!(super::where_the_next_start_serves(&live, &settings(None, "127.0.0.1")), None, "a moved bind sent the page to an address it may not reach; the page keeps its own host and only a port moves");
        assert_eq!(super::where_the_next_start_serves(&live, &settings(Some(0), "0.0.0.0")), None, "a port of the kernel's choosing was named before it is known");
        assert_eq!(super::where_the_next_start_serves(&live, &super::Settings { remembered_port: Some(1790), behind_a_proxy: true, ..Default::default() }), None, "a page behind a declared front was sent to the daemon's own port, past the front");
        assert_eq!(super::where_the_next_start_serves(&live, &super::Settings { enabled: false, remembered_port: Some(1790), ..Default::default() }), None, "a disabled dashboard sent the page somewhere");
    }

    #[test]
    fn an_address_origin_is_measured_against_the_listener_and_a_named_front_against_its_host() {
        let names = |origin: &str, host: &str, listening: Option<u16>, behind: bool| super::a_loopback_origin_names_this_listener(origin, host, listening, behind, false);
        assert!(names("http://127.0.0.1:1776", "127.0.0.1:1776", Some(1776), false), "the control failed: the listener's own loopback origin was refused");
        assert!(!names("http://127.0.0.1:1776", "127.0.0.1:1776", Some(1777), false), "a loopback origin on a port the listener does not hold was admitted because the Host header agreed with it");
        assert!(!names("http://localhost:1776", "localhost:1776", Some(1777), true), "a loopback origin behind a declared proxy was measured against the Host header");
        assert!(!names("http://10.0.0.20:1776", "10.0.0.20:1776", Some(1777), false), "a numeric origin on a port the listener does not hold was admitted because the Host header agreed with it");
        assert!(names("http://10.0.0.20:1777", "10.0.0.20:1776", Some(1777), false), "the control failed: a numeric origin on the listener's own port was refused");
        assert!(names("https://dash.example:8443", "dash.example:8443", Some(1776), true), "a TLS front reached by its name, on a port of its own, was refused");
        assert!(names("https://10.0.0.9:8443", "10.0.0.9:8443", Some(1776), true), "a declared front reached by its address on its own port was refused");
    }

    #[test]
    fn a_restart_that_moves_the_bind_lets_go_of_the_listener_it_carried() {
        use std::sync::Arc;
        let home = crate::storage::scratch::root().join(format!("moved-bind-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        let log = Arc::new(crate::daemon::log::DaemonLog::open(&home.join("daemon.log"), false).unwrap());
        let carried = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let held = carried.local_addr().unwrap();
        assert!(std::net::TcpListener::bind(("0.0.0.0", held.port())).is_err(), "the control failed: on this host a wildcard bind beside a listening loopback port succeeds, so this measures nothing");
        crate::daemon::carried::carry_for_a_test(carried);
        crate::daemon::carried::remember_where(&home, &[held]).unwrap();
        crate::daemon::carried::a_restart_begins(&home).unwrap();
        let moved = super::serve("0.0.0.0", None, log, Some(a_surface_at(&home)));
        let server = moved.unwrap_or_else(|why| panic!("a restart that moved dashboard.bind from 127.0.0.1 to 0.0.0.0 stayed off, because the daemon still held the listener it carried: {why}"));
        assert_eq!(server.port, held.port(), "the moved dashboard did not keep its port");
        assert!(crate::daemon::carried::carried_addresses().is_empty(), "the old listener is still held after the move");
        drop(server);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn the_port_a_restart_holds_outlasts_a_failed_start_until_a_bind_on_it_succeeds() {
        use std::sync::Arc;
        let home = crate::storage::scratch::root().join(format!("held-again-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        let log = Arc::new(crate::daemon::log::DaemonLog::open(&home.join("daemon.log"), false).unwrap());
        let squatter = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let held = squatter.local_addr().unwrap();
        crate::daemon::carried::remember_where(&home, &[held]).unwrap();
        crate::daemon::carried::a_restart_begins(&home).unwrap();
        assert!(super::serve("127.0.0.1", None, log.clone(), Some(a_surface_at(&home))).is_err(), "the control failed: the first restart did not stay off with its port taken");
        let long_ago = std::time::SystemTime::now() - crate::daemon::carried::A_RESTART_IS_STALE_AFTER - std::time::Duration::from_secs(5);
        for left in [crate::daemon::carried::LISTENING_FILE, crate::daemon::carried::RESTARTING_FILE] {
            if let Ok(file) = std::fs::File::options().write(true).open(home.join(left)) {
                file.set_modified(long_ago).unwrap();
            }
        }
        crate::daemon::carried::a_restart_begins(&home).unwrap();
        if let Ok(walked) = super::serve("127.0.0.1", None, log.clone(), Some(a_surface_at(&home))) {
            panic!("the second restart, its port {} still taken, walked to {} because the failed start did not keep its record fresh for the next restart", held.port(), walked.port);
        }
        drop(squatter);
        crate::daemon::carried::a_restart_begins(&home).unwrap();
        let server = super::serve("127.0.0.1", None, log.clone(), Some(a_surface_at(&home))).expect("the restart after the port was freed did not serve");
        assert_eq!(server.port, held.port(), "after the operator freed the port, the restart came back on another one, stranding the pages open on it");
        drop(server);
        assert!(crate::daemon::carried::held_before_a_restart(&home).is_empty(), "the record outlived the bind that used it, so a later plain start would be held too");
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn a_restart_of_a_daemon_that_never_listened_holds_no_port_an_earlier_daemon_left() {
        use std::sync::Arc;
        let home = crate::storage::scratch::root().join(format!("left-record-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        let log = Arc::new(crate::daemon::log::DaemonLog::open(&home.join("daemon.log"), false).unwrap());
        let squatter = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let held = squatter.local_addr().unwrap();
        crate::daemon::carried::remember_where(&home, &[held]).unwrap();
        crate::daemon::carried::a_restart_begins(&home).unwrap();
        assert_eq!(crate::daemon::carried::held_before_a_restart(&home), vec![held], "the control failed: a restart of the daemon that wrote the record did not hold its port");
        crate::daemon::carried::the_restart_came_back(&home);
        crate::daemon::carried::remember_where(&home, &[held]).unwrap();
        let disabled = crate::config::from_str_for_test("[dashboard]\nenabled = false\n");
        assert!(super::start(Some(&disabled), log.clone(), Some(a_surface_at(&home))).is_none(), "the control failed: a daemon with the dashboard turned off served it");
        crate::daemon::carried::a_restart_begins(&home).unwrap();
        assert!(crate::daemon::carried::held_before_a_restart(&home).is_empty(), "a restart of a daemon whose dashboard never listened was held to port {}, which only an earlier daemon had listened on", held.port());
        let server = super::serve("127.0.0.1", None, log, Some(a_surface_at(&home))).unwrap_or_else(|why| panic!("a restart of a daemon whose dashboard never listened stayed off over a port only an earlier daemon had held: {why}"));
        assert_ne!(server.port, held.port(), "the control failed: the dashboard bound a port another listener holds");
        drop(server);
        drop(squatter);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn a_restarted_dashboard_whose_port_was_taken_stays_off_and_says_why() {
        use std::sync::Arc;
        let home = crate::storage::scratch::root().join(format!("held-port-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        let log = Arc::new(crate::daemon::log::DaemonLog::open(&home.join("daemon.log"), false).unwrap());
        let squatter = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let held = squatter.local_addr().unwrap();
        crate::daemon::carried::remember_where(&home, &[held]).unwrap();
        crate::daemon::carried::a_restart_begins(&home).unwrap();
        let refused = super::serve("127.0.0.1", None, log.clone(), Some(a_surface_at(&home))).err().unwrap_or_else(|| panic!("a restarted dashboard whose port {} was taken served elsewhere", held.port()));
        assert!(refused.contains(&format!("127.0.0.1:{}", held.port())) && refused.contains("did not move to another port") && refused.contains("ss -ltnp"), "the refusal does not name the port, why, or who frees it: {refused}");
        drop(squatter);
        crate::daemon::carried::remember_where(&home, &[held]).unwrap();
        crate::daemon::carried::a_restart_begins(&home).unwrap();
        let server = super::serve("127.0.0.1", None, log, Some(a_surface_at(&home))).expect("the control failed: a restarted dashboard did not take back its free port");
        assert_eq!(server.port, held.port(), "a restarted dashboard came back on another port than the one it held");
        drop(server);
        let _ = std::fs::remove_dir_all(home);
    }


    #[test]
    fn a_pairing_poll_the_book_could_not_answer_is_not_a_pairing_that_is_gone() {
        assert!(super::a_pairing_that_is_gone(super::super::devices::NO_LONGER_WAITING));
        assert!(super::a_pairing_that_is_gone(super::super::devices::NOT_PAIRED));
        assert!(
            !super::a_pairing_that_is_gone("devices.json is held by something else right now"),
            "a busy device book was answered as a pairing that is gone, so the page abandoned a live pairing"
        );
    }

    fn a_door_for_pages(tag: &str, reachable: super::Reachable) -> (std::sync::Arc<crate::daemon::browser::Surface>, u16, std::path::PathBuf) {
        a_door_for_pages_with_lifetime(tag, reachable, crate::daemon::browser::LAUNCH_LINK_LIFETIME)
    }

    fn a_door_for_pages_with_lifetime(tag: &str, reachable: super::Reachable, lifetime: std::time::Duration) -> (std::sync::Arc<crate::daemon::browser::Surface>, u16, std::path::PathBuf) {
        use std::sync::Arc;
        let home = crate::storage::scratch::root().join(format!("{tag}-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        let layout = crate::storage::Layout::at(&home);
        let registry = crate::daemon::registry::Registry::new(home.clone(), crate::daemon::perm::Broker::new());
        let access = Arc::new(crate::daemon::browser::Access::new("launch".into(), crate::daemon::browser::UNREACHED_GRACE).with_link_lifetime(lifetime).at_home(&home));
        let surface = Arc::new(crate::daemon::browser::Surface {
            mcp: Arc::new(crate::mcp::listen::Control::new(registry.clone(), layout.clone(), Default::default(), Default::default())),
            stores: Arc::new(crate::storage::stores::Roots::under_home(&layout)),
            registry, access, policy: Default::default(),
        });
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = Arc::new(crate::daemon::log::DaemonLog::open(&home.join("daemon.log"), false).unwrap());
        let serving = surface.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                super::handle_connection(&mut super::Conn::Plain(stream), &log, Some(&serving), &reachable, None, false);
            }
        });
        (surface, port, home)
    }

    fn posted_from(from: [u8; 4], port: u16, path: &str, token: Option<&str>, extra: &str, body: &str) -> (String, serde_json::Value) {
        let (status, json) = posted_without_unlocking(from, port, path, token, extra, body);
        if path == "/api/hello" && status.contains("200") && let Some(token) = json.get("token").and_then(serde_json::Value::as_str) {
            let action = if json["password_set"] == true { "unlock" } else { "password_setup" };
            let (unlocked, reply) = posted_from(from, port, "/api/devices", Some(token), extra, &serde_json::json!({"action":action,"password":"correct horse battery"}).to_string());
            assert!(unlocked.contains("200"), "fixture password unlock failed: {unlocked} {reply}");
        }
        (status, json)
    }

    fn posted_without_unlocking(from: [u8; 4], port: u16, path: &str, token: Option<&str>, extra: &str, body: &str) -> (String, serde_json::Value) {
        use std::io::{Read, Write};
        use std::os::fd::FromRawFd;
        // SAFETY: a fresh socket is bound and connected with plain sockaddr_in values, and its descriptor is handed to a TcpStream that owns it from then on.
        let mut stream = unsafe {
            let fd = libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0);
            assert!(fd >= 0);
            let mut local: libc::sockaddr_in = std::mem::zeroed();
            local.sin_family = libc::AF_INET as libc::sa_family_t;
            local.sin_addr.s_addr = u32::from_ne_bytes(from);
            assert_eq!(libc::bind(fd, &local as *const libc::sockaddr_in as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t), 0);
            let mut remote: libc::sockaddr_in = std::mem::zeroed();
            remote.sin_family = libc::AF_INET as libc::sa_family_t;
            remote.sin_port = port.to_be();
            remote.sin_addr.s_addr = u32::from_ne_bytes([127, 0, 0, 1]);
            assert_eq!(libc::connect(fd, &remote as *const libc::sockaddr_in as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t), 0);
            std::net::TcpStream::from_raw_fd(fd)
        };
        stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        let token = token.map(|token| format!("{}: {token}\r\n", crate::daemon::browser::TOKEN_HEADER)).unwrap_or_default();
        let host = if extra.starts_with("Host:") { String::new() } else { format!("Host: 127.0.0.1:{port}\r\n") };
        write!(stream, "POST {path} HTTP/1.1\r\n{host}Origin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\n{token}{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer);
        let status = answer.lines().next().unwrap_or_default().to_string();
        let json: serde_json::Value = answer.split_once("\r\n\r\n").and_then(|(_, body)| serde_json::from_str(body).ok()).unwrap_or_default();
        (status, json)
    }

    fn paired_rows(home: &std::path::Path) -> Vec<String> {
        crate::daemon::devices::read_the_book(home).unwrap().paired.into_iter().map(|row| row.id).collect()
    }

    #[test]
    fn a_launch_page_is_paired_only_in_the_step_that_selects_the_first_password() {
        let key = "d".repeat(64);
        let enrolling = serde_json::json!({"launch":"launch","sign_in_key":key,"label":"Brave on Android"}).to_string();
        let (_surface, port, home) = a_door_for_pages("launch-pairs-with-password", super::Reachable::at("127.0.0.1", ""));
        let (opened, hello) = posted_without_unlocking([127, 0, 0, 1], port, "/api/hello", None, "", &enrolling);
        let token = hello["token"].as_str().unwrap_or_default().to_string();
        let paired_at_hello = paired_rows(&home);
        let (selected, chosen) = posted_without_unlocking([127, 0, 0, 1], port, "/api/devices", Some(&token), "", &serde_json::json!({"action":"password_setup","password":"correct horse battery","sign_in_key":key,"label":"Brave on Android"}).to_string());
        let paired_with_the_password = paired_rows(&home);
        std::fs::remove_dir_all(&home).unwrap();
        assert!(opened.contains("200") && !token.is_empty(), "the control failed: the launch link did not open a page: {opened} {hello}");
        assert!(paired_at_hello.is_empty() && hello.get("device_id").is_none(), "a launch link paired a browser at full access while no user password existed: {paired_at_hello:?} {hello}");
        assert_eq!(hello["pairs_with_the_password"], true, "the page was not told its pairing waits for the password: {hello}");
        assert!(selected.contains("200"), "the page could not select the first password: {selected} {chosen}");
        assert_eq!(paired_with_the_password, vec![chosen["device_id"].as_str().unwrap_or("no device id in the reply").to_string()], "selecting the first password did not pair the page that selected it: {chosen}");
    }

    #[test]
    fn a_waiting_launch_page_is_paired_when_it_unlocks_with_a_password_set_at_the_machine() {
        let key = "f".repeat(64);
        let (_surface, port, home) = a_door_for_pages("launch-pairs-at-unlock", super::Reachable::at("127.0.0.1", ""));
        let (_, hello) = posted_without_unlocking([127, 0, 0, 1], port, "/api/hello", None, "", &serde_json::json!({"launch":"launch","sign_in_key":key,"label":"Brave on Android"}).to_string());
        let token = hello["token"].as_str().unwrap_or_default().to_string();
        let paired_before = paired_rows(&home);
        crate::daemon::credentials::set_a_one_round_password(&home);
        let (unlocked, reply) = posted_without_unlocking([127, 0, 0, 1], port, "/api/devices", Some(&token), "", &serde_json::json!({"action":"unlock","password":"correct horse battery","sign_in_key":key,"label":"Brave on Android"}).to_string());
        let paired_after = paired_rows(&home);
        std::fs::remove_dir_all(&home).unwrap();
        assert!(paired_before.is_empty(), "a launch link paired a browser while no user password existed: {paired_before:?} {hello}");
        assert!(unlocked.contains("200"), "the control failed: the page could not unlock with the password set at the machine: {unlocked} {reply}");
        assert_eq!(paired_after, vec![reply["device_id"].as_str().unwrap_or("no device id in the reply").to_string()], "unlocking did not pair the page that waited for the password: {reply}");
    }

    #[test]
    fn a_launch_link_opened_twice_late_or_never_printed_is_told_which() {
        let (surface, port, home) = a_door_for_pages_with_lifetime("launch-link-refusals", super::Reachable::at("127.0.0.1", ""), std::time::Duration::from_millis(400));
        let (first, _) = posted_from([127, 0, 0, 1], port, "/api/hello", None, "", r#"{"launch":"launch"}"#);
        let (again, said_again) = posted_without_unlocking([127, 0, 0, 1], port, "/api/hello", None, "", r#"{"launch":"launch"}"#);
        let lapsing = surface.access.launch_token();
        std::thread::sleep(std::time::Duration::from_millis(600));
        let (late, said_late) = posted_without_unlocking([127, 0, 0, 1], port, "/api/hello", None, "", &serde_json::json!({"launch": lapsing}).to_string());
        let (never, said_never) = posted_without_unlocking([127, 0, 0, 1], port, "/api/hello", None, "", r#"{"launch":"never-printed"}"#);
        let logged = std::fs::read_to_string(home.join("daemon.log")).unwrap_or_default();
        std::fs::remove_dir_all(&home).unwrap();
        assert!(first.contains("200"), "the control failed: the printed link did not open a page: {first}");
        assert!(again.contains("403") && said_again["error"] == super::super::browser::LINK_ALREADY_USED, "a link opened twice was not told it was already used: {again} {said_again}");
        assert!(late.contains("403") && said_late["error"] == super::super::browser::LINK_LAPSED, "a link opened late was not told it lapsed: {late} {said_late}");
        assert!(never.contains("403") && said_never["error"] == super::super::browser::LINK_IS_NOT_THIS_DAEMONS, "a link never printed here was not given the honest union: {never} {said_never}");
        for (case, line) in [("used", "was already used to open a page"), ("lapsed", "lapsed before it was opened"), ("unknown", "has no record of")] {
            assert!(logged.contains(line), "the daemon log does not tell the {case} case apart: {logged}");
        }
        assert!(!logged.contains("which a link from before a restart never is"), "the log still blames every refused link on a restart: {logged}");
    }

    #[test]
    fn a_paired_browser_refused_the_first_password_is_told_how_to_fix_it_without_sudo() {
        let (_surface, port, home) = a_door_for_pages("paired-may-not-choose", super::Reachable::at("127.0.0.1", ""));
        crate::daemon::credentials::set_a_one_round_password(&home);
        let (pairing, code) = crate::daemon::devices::ask_to_pair(&home, "Phone", "127.0.0.1").unwrap();
        crate::daemon::devices::approve_code(&home, &code, crate::daemon::levels::Level::Admin).unwrap();
        let secret = crate::daemon::devices::approval_for(&home, &pairing).unwrap().unwrap().secret().unwrap().to_string();
        std::fs::remove_file(crate::daemon::credentials::password_path(&home)).unwrap();
        let (signed, hello) = posted_without_unlocking([127, 0, 0, 1], port, "/api/hello", None, "", &serde_json::json!({"device": secret}).to_string());
        let token = hello["token"].as_str().unwrap_or_default().to_string();
        let device = paired_rows(&home).pop().unwrap_or_default();
        let (refused, said) = posted_without_unlocking([127, 0, 0, 1], port, "/api/devices", Some(&token), "", r#"{"action":"password_setup","password":"correct horse battery"}"#);
        let (_, launch) = posted_without_unlocking([127, 0, 0, 1], port, "/api/hello", None, "", r#"{"launch":"launch"}"#);
        let (selected, chosen) = posted_without_unlocking([127, 0, 0, 1], port, "/api/devices", launch["token"].as_str(), "", r#"{"action":"password_setup","password":"correct horse battery"}"#);
        std::fs::remove_dir_all(&home).unwrap();
        assert!(signed.contains("200") && !token.is_empty(), "the control failed: the paired browser did not sign in: {signed} {hello}");
        assert!(refused.contains("403"), "a paired browser chose the first password: {refused} {said}");
        assert_eq!(said["refused"], "browser_already_paired", "{said}");
        assert_eq!(said["device_id"], device.as_str(), "{said}");
        let message = said["message"].as_str().unwrap_or_default();
        assert!(message.contains(&format!("devices revoke {device}`")) && message.contains("No user password is set yet"), "the refusal did not name the revoke for this browser: {message}");
        assert!(!message.contains("sudo ") && !message.contains("already set on this"), "a browser with no password set was told a password exists or sent to sudo: {message}");
        assert!(selected.contains("200"), "the control failed: a browser that is not paired could not select the first password: {selected} {chosen}");
    }

    #[test]
    fn a_launch_page_refused_the_first_password_because_one_is_set_is_told_to_unlock_or_reset() {
        let (_surface, port, home) = a_door_for_pages("password-already-set", super::Reachable::at("127.0.0.1", ""));
        let (_, launch) = posted_without_unlocking([127, 0, 0, 1], port, "/api/hello", None, "", r#"{"launch":"launch"}"#);
        crate::daemon::credentials::set_a_one_round_password(&home);
        let (refused, said) = posted_without_unlocking([127, 0, 0, 1], port, "/api/devices", launch["token"].as_str(), "", r#"{"action":"password_setup","password":"another horse battery"}"#);
        std::fs::remove_dir_all(&home).unwrap();
        assert!(refused.contains("403"), "a second first password was accepted: {refused} {said}");
        assert_eq!(said["refused"], "password_already_set", "{said}");
        assert!(said.get("device_id").is_none(), "{said}");
        assert_eq!(said["message"], crate::daemon::credentials::already_set().as_str(), "{said}");
        assert_eq!(said["password_shortest"], crate::daemon::credentials::SHORTEST, "the page was not told the shortest password: {said}");
    }

    #[test]
    fn a_launch_page_renewed_before_it_selects_the_first_password_is_still_told_its_pairing_waits() {
        let key = "a".repeat(64);
        let (_surface, port, home) = a_door_for_pages("renewed-pairs-with-password", super::Reachable::at("127.0.0.1", ""));
        let (_, hello) = posted_without_unlocking([127, 0, 0, 1], port, "/api/hello", None, "", &serde_json::json!({"launch":"launch","sign_in_key":key,"label":"Brave on Android"}).to_string());
        let token = hello["token"].as_str().unwrap_or_default().to_string();
        let spare = hello["launch"].as_str().unwrap_or_default().to_string();
        let (renewed, again) = posted_without_unlocking([127, 0, 0, 1], port, "/api/hello", None, "", &serde_json::json!({"launch": spare, "token": token}).to_string());
        let next = again["token"].as_str().unwrap_or_default().to_string();
        let (selected, chosen) = posted_without_unlocking([127, 0, 0, 1], port, "/api/devices", Some(&next), "", &serde_json::json!({"action":"password_setup","password":"correct horse battery","sign_in_key":key,"label":"Brave on Android"}).to_string());
        let paired = paired_rows(&home);
        let (_, after) = posted_without_unlocking([127, 0, 0, 1], port, "/api/hello", None, "", &serde_json::json!({"launch": again["launch"], "token": next}).to_string());
        std::fs::remove_dir_all(&home).unwrap();
        assert!(renewed.contains("200") && !next.is_empty(), "the control failed: the page could not renew: {renewed} {again}");
        assert_eq!(again["pairs_with_the_password"], true, "a page renewed before the first password was not told its pairing waits for it: {again}");
        assert!(selected.contains("200") && paired == vec![chosen["device_id"].as_str().unwrap_or("no device id").to_string()], "the renewed page was not paired in the password step: {selected} {chosen} {paired:?}");
        assert!(after.get("pairs_with_the_password").is_none(), "a page whose password exists was still told to wait for it: {after}");
    }

    #[test]
    fn an_unusable_password_file_is_not_a_password_and_pairs_nothing() {
        let (_surface, port, home) = a_door_for_pages("unusable-verifier", super::Reachable::at("127.0.0.1", ""));
        std::fs::write(crate::daemon::credentials::password_path(&home), "{}").unwrap();
        let (_, hello) = posted_without_unlocking([127, 0, 0, 1], port, "/api/hello", None, "", &serde_json::json!({"launch":"launch","sign_in_key":"b".repeat(64),"label":"Phone"}).to_string());
        let (_, code) = crate::daemon::devices::ask_to_pair(&home, "Tablet", "127.0.0.1").unwrap();
        let approved = crate::daemon::devices::approve_code(&home, &code, crate::daemon::levels::Level::Admin);
        let (refused, said) = posted_without_unlocking([127, 0, 0, 1], port, "/api/devices", hello["token"].as_str(), "", r#"{"action":"password_setup","password":"correct horse battery"}"#);
        let usable = crate::daemon::credentials::is_set(&home);
        let paired = paired_rows(&home);
        crate::daemon::credentials::set_a_one_round_password(&home);
        let control = crate::daemon::credentials::is_set(&home) && crate::daemon::devices::approve_code(&home, &code, crate::daemon::levels::Level::Admin).is_ok();
        std::fs::remove_dir_all(&home).unwrap();
        assert!(!usable && hello["password_set"] == false, "an empty JSON object was taken for a user password: {hello}");
        assert_eq!(approved, Err(crate::daemon::devices::NO_PASSWORD_TO_GUARD_IT.to_string()), "an approval paired at full access over an unusable password file");
        assert!(paired.is_empty() && hello.get("device_id").is_none(), "a device was paired over an unusable password file: {paired:?} {hello}");
        assert!(refused.contains("403") && said["message"].as_str().is_some_and(|message| message.contains("is damaged")) && said["refused"] != "password_already_set", "an unusable password file was not named as damaged, or was overwritten: {refused} {said}");
        assert!(control, "the control failed: a usable verifier was not a password, or the code could not be approved then");
    }

    #[test]
    fn a_launch_page_opened_after_the_password_exists_is_paired_at_once() {
        let key = "e".repeat(64);
        let (_surface, port, home) = a_door_for_pages("launch-pairs-at-once", super::Reachable::at("127.0.0.1", ""));
        crate::daemon::credentials::set_a_one_round_password(&home);
        let (opened, hello) = posted_without_unlocking([127, 0, 0, 1], port, "/api/hello", None, "", &serde_json::json!({"launch":"launch","sign_in_key":key,"label":"Firefox on Linux"}).to_string());
        let paired = paired_rows(&home);
        std::fs::remove_dir_all(&home).unwrap();
        assert!(opened.contains("200"), "the launch link did not open a page: {opened} {hello}");
        assert_eq!(paired, vec![hello["device_id"].as_str().unwrap_or("no device id in the reply").to_string()], "a launch page opened once the password existed was not paired: {hello}");
        assert!(hello.get("pairs_with_the_password").is_none(), "a page whose password exists was told to wait for it: {hello}");
    }

    #[test]
    fn a_page_token_and_its_spare_link_work_only_from_the_address_that_signed_in() {
        let (surface, port, home) = a_door_for_pages("token-bound", super::Reachable::at("127.0.0.1", ""));
        let (signed, hello) = posted_from([127, 0, 0, 1], port, "/api/hello", None, "", r#"{"launch":"launch"}"#);
        assert!(signed.contains("200"), "the control failed: the launch link did not sign in: {signed} {hello}");
        let token = hello["token"].as_str().unwrap().to_string();
        let spare = hello["launch"].as_str().unwrap().to_string();
        let (elsewhere, said) = posted_from([127, 0, 0, 2], port, "/api/call", Some(&token), "", r#"{"type":"version"}"#);
        let (here, _) = posted_from([127, 0, 0, 1], port, "/api/call", Some(&token), "", r#"{"type":"version"}"#);
        let (spare_elsewhere, opened) = posted_from([127, 0, 0, 2], port, "/api/hello", None, "", &format!(r#"{{"launch":"{spare}"}}"#));
        let level = surface.access.find(&token).map(|page| page.its_level());
        std::fs::remove_dir_all(&home).unwrap();
        assert!(here.contains("200"), "the control failed: the page could not call from its own address: {here}");
        assert!(elsewhere.contains("401"), "a page token replayed from another address was served: {elsewhere} {said}");
        assert!(!spare_elsewhere.contains("200"), "a spare launch link replayed from another address opened a page: {spare_elsewhere} {opened}");
        assert_eq!(level, Some(crate::daemon::levels::Level::Admin), "the control failed: a page opened on this machine is not at admin");
    }

    #[test]
    fn a_token_sent_in_clear_to_a_tls_listener_is_revoked_and_never_logged() {
        use std::io::{Read, Write};
        let (surface, port, home) = a_door_for_pages("clear-token", super::Reachable::at("127.0.0.1", ""));
        let (token, _) = a_launch_page(port, "");
        assert!(surface.access.find(&token).is_some(), "the control failed: the page token is not live before it is sent in clear");
        let log_at = home.join("clear.log");
        let log = crate::daemon::log::DaemonLog::open(&log_at, false).unwrap();
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let send = |presented: &str| {
            let mut client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            client.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
            let at = listener.local_addr().unwrap();
            write!(client, "POST /api/call HTTP/1.1\r\nHost: {at}\r\n{}: {presented}\r\nContent-Length: 0\r\n\r\n", crate::daemon::browser::TOKEN_HEADER).unwrap();
            let (server, _) = listener.accept().unwrap();
            let mut conn = super::Conn::Plain(server);
            super::handle_connection(&mut conn, &log, Some(&surface), &super::Reachable::at("127.0.0.1", ""), Some("AB:CD"), true);
            drop(conn);
            let mut answer = String::new();
            let _ = client.read_to_string(&mut answer);
            answer
        };
        let unknown = send("a-token-this-daemon-never-made");
        let kept_through_another = surface.access.find(&token).is_some();
        let answered = send(&token);
        let revoked = surface.access.find(&token).is_none();
        let written = std::fs::read_to_string(&log_at).unwrap_or_default();
        std::fs::remove_dir_all(&home).unwrap();
        assert!(answered.starts_with("HTTP/1.1 307") && unknown.starts_with("HTTP/1.1 307"), "the control failed: a plain request on the TLS listener was not redirected: {answered}");
        assert!(revoked, "a page token sent in clear on the HTTPS port still opens the page");
        assert!(kept_through_another, "the control failed: a token sent in clear revoked a page token that was never sent");
        assert!(written.contains("revoked"), "the daemon log does not say a token sent in clear was revoked: {written}");
        assert!(!written.contains(&token) && !written.contains("a-token-this-daemon-never-made"), "the daemon log printed a token: {written}");
        assert_eq!(written.matches("revoked").count(), 1, "a token this daemon never made was logged as revoked: {written}");
    }

    fn a_launch_page(port: u16, extra: &str) -> (String, String) {
        let (status, hello) = posted_from([127, 0, 0, 1], port, "/api/hello", None, extra, r#"{"launch":"launch"}"#);
        assert!(status.contains("200"), "the control failed: {status} {hello}");
        let token = hello["token"].as_str().unwrap().to_string();
        let spare = hello["launch"].as_str().unwrap().to_string();
        assert!(!token.is_empty() && !spare.is_empty(), "the control failed: no page or spare");
        let (called, said) = posted_from([127, 0, 0, 1], port, "/api/call", Some(&token), extra, r#"{"type":"version"}"#);
        assert!(called.contains("200"), "the control failed: {called} {said}");
        (token, spare)
    }

    fn opening_a_spare(port: u16, token: &str, spare: &str, extra: &str) -> (String, serde_json::Value) {
        posted_from([127, 0, 0, 1], port, "/api/hello", None, extra, &serde_json::json!({"launch": spare, "token": token}).to_string())
    }

    #[test]
    fn a_live_pages_spare_renews_after_the_printed_link_lifetime() {
        let (surface, port, home) = a_door_for_pages_with_lifetime("spare-expired", super::Reachable::at("127.0.0.1", ""), std::time::Duration::from_millis(200));
        let (token, spare) = a_launch_page(port, "");
        std::thread::sleep(std::time::Duration::from_millis(400));
        let (status, said) = opening_a_spare(port, &token, &spare, "");
        std::fs::remove_dir_all(home).unwrap();
        assert!(status.contains("200"), "a live page could not renew after the printed-link lifetime: {status} {said}");
        assert!(surface.access.find(&token).is_none(), "renewal left the old page token admitted");
    }

    #[test]
    fn a_spare_whose_page_said_bye_opens_no_page() {
        let (_surface, port, home) = a_door_for_pages("spare-closed", super::Reachable::at("127.0.0.1", ""));
        let (token, spare) = a_launch_page(port, "");
        let (bye, body) = posted_from([127, 0, 0, 1], port, "/api/bye", Some(&token), "", "");
        assert!(bye.contains("200") && body["closed"] == true, "the control failed: {bye} {body}");
        let (status, said) = opening_a_spare(port, &token, &spare, "");
        std::fs::remove_dir_all(home).unwrap();
        assert!(!status.contains("200"), "a closed page's spare opened a page: {status} {said}");
    }

    #[test]
    fn a_spare_whose_page_token_was_revoked_opens_no_page() {
        let (surface, port, home) = a_door_for_pages("spare-revoked", super::Reachable::at("127.0.0.1", ""));
        let (token, spare) = a_launch_page(port, "");
        surface.access.forget(&token);
        assert!(surface.access.find(&token).is_none(), "the control failed: the page token survived");
        let (status, said) = opening_a_spare(port, &token, &spare, "");
        std::fs::remove_dir_all(home).unwrap();
        assert!(!status.contains("200"), "a revoked page's spare opened a page: {status} {said}");
    }

    #[test]
    fn a_spare_whose_page_is_locked_down_opens_no_page() {
        let (surface, port, home) = a_door_for_pages("spare-locked", super::Reachable::at("127.0.0.1", "").behind_a_proxy(true));
        let (token, spare) = a_launch_page(port, "");
        let page = surface.access.find(&token).unwrap();
        assert!(!page.suspended_by_a_lockdown(&home), "the control failed: the page was already held");
        crate::daemon::devices::lock_down(&home).unwrap();
        assert!(page.suspended_by_a_lockdown(&home), "the control failed: lockdown did not hold the page");
        let (status, said) = opening_a_spare(port, &token, &spare, "");
        std::fs::remove_dir_all(home).unwrap();
        assert!(!status.contains("200"), "a locked-down page's spare opened a page: {status} {said}");
    }

    #[test]
    fn a_page_whose_renewal_is_refused_is_told_why_and_not_that_its_link_is_stale() {
        let (surface, port, home) = a_door_for_pages("renewal-said-locked", super::Reachable::at("127.0.0.1", "").behind_a_proxy(true));
        let (token, spare) = a_launch_page(port, "");
        crate::daemon::devices::lock_down(&home).unwrap();
        let (locked, said_locked) = opening_a_spare(port, &token, &spare, "");
        drop(surface);
        std::fs::remove_dir_all(home).unwrap();
        let (surface, port, home) = a_door_for_pages("renewal-said-closed", super::Reachable::at("127.0.0.1", ""));
        let (token, spare) = a_launch_page(port, "");
        surface.access.forget(&token);
        let (closed, said_closed) = opening_a_spare(port, &token, &spare, "");
        let (stale, said_stale) = posted_from([127, 0, 0, 1], port, "/api/hello", None, "", r#"{"launch":"never-minted"}"#);
        std::fs::remove_dir_all(home).unwrap();
        let printed = super::super::browser::LINK_IS_NOT_THIS_DAEMONS;
        assert!(!locked.contains("200") && !closed.contains("200") && !stale.contains("200"), "the control failed: a refused renewal or an unknown link opened a page: {locked} {closed} {stale}");
        assert_eq!(said_stale["error"], printed, "the control failed: an unknown printed link is not told it is not this daemon's");
        let said_locked = said_locked["error"].as_str().unwrap_or_default().to_string();
        assert!(said_locked.contains("locked down"), "a page whose renewal a lockdown refused was not told of the lockdown: {said_locked}");
        let said_closed = said_closed["error"].as_str().unwrap_or_default().to_string();
        for said in [&said_locked, &said_closed] {
            assert!(said != printed && !said.contains("ten minutes of being printed") && !said.contains("before the daemon last started"), "a live page's refused renewal was blamed on a printed link's lifetime or a restart: {said}");
            assert!(said.contains("resolute dashboard"), "a page whose renewal was refused was not told how to open a new one: {said}");
        }
    }

    #[test]
    fn a_withdrawn_renewal_during_a_lockdown_is_told_the_lockdown_is_lifted_from_home_first() {
        let (surface, port, home) = a_door_for_pages("renewal-withdrawn-locked", super::Reachable::at("127.0.0.1", "").behind_a_proxy(true));
        let (token, spare) = a_launch_page(port, "");
        surface.access.forget(&token);
        crate::daemon::devices::lock_down(&home).unwrap();
        let (status, said) = opening_a_spare(port, &token, &spare, "");
        let (other, said_other) = opening_a_spare(port, "not-a-page-token", &spare, "");
        std::fs::remove_dir_all(home).unwrap();
        assert!(!status.contains("200") && !other.contains("200"), "the control failed: a withdrawn renewal opened a page: {status} {said} {other} {said_other}");
        let said = said["error"].as_str().unwrap_or_default().to_string();
        assert!(said.contains("resolute dashboard"), "the control failed: a withdrawn renewal is not told how to open a new page: {said}");
        let lifted = said.find("lifted from home");
        assert!(lifted.is_some(), "a withdrawn renewal is sent to print a new address with no word that a lockdown must be lifted from home first, though a page away from home cannot sign in while it holds: {said}");
        assert!(!said.contains("is locked down") && !said_other["error"].as_str().unwrap_or_default().contains("is locked down"), "a renewal whose token is no page was told a lockdown holds: {said} {said_other}");
    }

    #[test]
    fn a_hello_whose_token_is_no_page_learns_nothing_of_a_lockdown() {
        let (_surface, port, home) = a_door_for_pages("renewal-said-nothing", super::Reachable::at("127.0.0.1", "").behind_a_proxy(true));
        let (_token, spare) = a_launch_page(port, "");
        crate::daemon::devices::lock_down(&home).unwrap();
        let (status, said) = opening_a_spare(port, "not-a-page-token", &spare, "");
        std::fs::remove_dir_all(home).unwrap();
        assert!(!status.contains("200"), "the control failed: a spare opened with a token that is no page: {status} {said}");
        let said = said["error"].as_str().unwrap_or_default().to_string();
        assert!(!said.contains("is locked down"), "a hello with a token that belongs to no page was told a lockdown holds: {said}");
    }

    #[test]
    fn a_locked_down_page_gets_no_new_spare() {
        let (surface, port, home) = a_door_for_pages("spare-mint-held", super::Reachable::at("127.0.0.1", "").behind_a_proxy(true));
        let (token, previous) = a_launch_page(port, "");
        crate::daemon::devices::lock_down(&home).unwrap();
        let spare = surface.access.spare_launch_token_for(&token);
        crate::daemon::devices::lift_the_lockdown(&home).unwrap();
        let (status, said) = opening_a_spare(port, &token, &previous, "");
        std::fs::remove_dir_all(home).unwrap();
        assert!(spare.is_empty(), "a page held by lockdown was handed a new spare");
        assert!(!status.contains("200"), "spare minting preserved a held page's old spare: {status} {said}");
    }

    #[test]
    fn a_fresh_spare_from_a_live_page_opens_one_page_once() {
        let (surface, port, home) = a_door_for_pages("spare-live", super::Reachable::at("127.0.0.1", ""));
        let (token, spare) = a_launch_page(port, "");
        let (status, said) = opening_a_spare(port, &token, &spare, "");
        let (again, body) = opening_a_spare(port, &token, &spare, "");
        std::fs::remove_dir_all(home).unwrap();
        assert!(status.contains("200"), "a live page's fresh spare was refused: {status} {said}");
        assert!(surface.access.find(&token).is_none(), "renewal left the old page token admitted");
        assert!(!again.contains("200"), "one spare opened two pages: {again} {body}");
    }

    #[test]
    fn a_spare_without_its_page_token_opens_no_page() {
        let (_surface, port, home) = a_door_for_pages("spare-proof", super::Reachable::at("127.0.0.1", ""));
        let (token, spare) = a_launch_page(port, "");
        let (status, said) = opening_a_spare(port, "", &spare, "");
        std::fs::remove_dir_all(home).unwrap();
        assert!(!token.is_empty());
        assert!(!status.contains("200"), "a spare without its page token opened a page: {status} {said}");
    }

    #[test]
    fn a_spare_with_another_pages_token_opens_no_page() {
        let (surface, port, home) = a_door_for_pages("spare-other-proof", super::Reachable::at("127.0.0.1", ""));
        let (_, spare) = a_launch_page(port, "");
        let other = surface.access.exchange_launch_token(&surface.access.launch_token(), "another page".into()).unwrap();
        let (status, said) = opening_a_spare(port, &other, &spare, "");
        std::fs::remove_dir_all(home).unwrap();
        assert!(!status.contains("200"), "another page's token opened a spare: {status} {said}");
    }

    #[test]
    fn a_spare_replaces_its_page_when_all_page_slots_are_held() {
        let (surface, port, home) = a_door_for_pages("spare-at-capacity", super::Reachable::at("127.0.0.1", ""));
        let (token, spare) = a_launch_page(port, "");
        for _ in 1..crate::daemon::browser::MOST_BROWSERS {
            surface.access.exchange_launch_token(&surface.access.launch_token(), "another page".into()).unwrap();
        }
        let (status, said) = opening_a_spare(port, &token, &spare, "");
        std::fs::remove_dir_all(home).unwrap();
        assert!(status.contains("200"), "renewal needed an extra page slot: {status} {said}");
        assert!(surface.access.find(&token).is_none(), "renewal left the old page token admitted");
    }

    fn disconnect_a_pages_stream(surface: &crate::daemon::browser::Surface, port: u16, token: &str) {
        use std::io::{BufRead, Write};
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        write!(stream, "GET /api/stream HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Resolute-Token: {token}\r\n\r\n").unwrap();
        let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.contains("200"), "the stream control failed: {line}");
        while line != "\r\n" {
            line.clear();
            assert!(reader.read_line(&mut line).unwrap() > 0);
        }
        stream.shutdown(std::net::Shutdown::Both).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while surface.access.find(token).is_some() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(surface.access.find(token).is_none(), "the disconnected page kept its slot");
    }

    #[test]
    fn a_live_page_renews_after_its_stream_disconnects() {
        let (surface, port, home) = a_door_for_pages("spare-disconnected", super::Reachable::at("127.0.0.1", ""));
        let (token, spare) = a_launch_page(port, "");
        disconnect_a_pages_stream(&surface, port, &token);
        let (status, said) = opening_a_spare(port, &token, &spare, "");
        std::fs::remove_dir_all(home).unwrap();
        assert!(status.contains("200"), "a disconnected live page could not renew: {status} {said}");
    }

    #[test]
    fn a_disconnected_pages_bye_withdraws_its_spare() {
        let (surface, port, home) = a_door_for_pages("spare-disconnected-bye", super::Reachable::at("127.0.0.1", ""));
        let (token, spare) = a_launch_page(port, "");
        disconnect_a_pages_stream(&surface, port, &token);
        let (bye, body) = posted_from([127, 0, 0, 1], port, "/api/bye", Some(&token), "", "");
        let (status, said) = opening_a_spare(port, &token, &spare, "");
        std::fs::remove_dir_all(home).unwrap();
        assert!(bye.contains("200") && body["closed"] == true, "a disconnected page could not close its spare: {bye} {body}");
        assert!(!status.contains("200"), "a closed disconnected page renewed: {status} {said}");
    }

    #[test]
    fn lifting_a_lockdown_does_not_restore_the_spares_it_withdrew() {
        let (surface, port, home) = a_door_for_pages("spare-lockdown-lifted", super::Reachable::at("127.0.0.1", ""));
        let (token, spare) = a_launch_page(port, "Via: 1.1 edge\r\n");
        let printed = surface.access.launch_token();
        let (signed, hello) = posted_from([127, 0, 0, 1], port, "/api/hello", None, "", &serde_json::json!({"launch": printed}).to_string());
        assert!(signed.contains("200"), "the home control failed: {signed} {hello}");
        let home_token = hello["token"].as_str().unwrap();
        let (locked, body) = posted_from([127, 0, 0, 1], port, "/api/devices", Some(home_token), "", r#"{"action":"lockdown"}"#);
        assert!(locked.contains("200") && body["locked_down"] == true, "the lockdown control failed: {locked} {body}");
        crate::daemon::devices::lift_the_lockdown(&home).unwrap();
        let handed_late = surface.access.spare_launch_token_for(&token);
        let (status, said) = opening_a_spare(port, &token, &spare, "Via: 1.1 edge\r\n");
        std::fs::remove_dir_all(home).unwrap();
        assert!(!status.contains("200"), "lifting lockdown revived a withdrawn spare: {status} {said}");
        assert!(handed_late.is_empty(), "a delayed hello minted a replacement spare after lockdown was lifted");
    }

    #[test]
    fn a_home_network_peer_naming_this_machine_by_a_loopback_name_is_a_forwarder() {
        let subnets = [("10.0.0.20".parse().unwrap(), "255.255.255.0".parse().unwrap())];
        let home = |peer: &str, host: Option<&str>| super::home_by_peer_and_host(peer.parse().unwrap(), host, &subnets);
        for (peer, host) in [("127.0.0.1", Some("127.0.0.1:1776")), ("127.0.0.1", Some("localhost:1776")), ("::1", Some("[::1]:1776")), ("10.0.0.7", Some("resolute-box:1776")), ("10.0.0.7", Some("10.0.0.20:1776"))] {
            assert!(home(peer, host), "the control failed: a page at {peer} naming {host:?} no longer counts as home");
        }
        assert!(!home("100.101.102.103", Some("resolute-box:1776")), "the control failed: a tailnet peer counted as home");
        for host in ["localhost:1776", "127.0.0.1:1776", "[::1]:1776"] {
            assert!(!home("10.0.0.7", Some(host)), "a home-network peer naming this machine as `{host}` is a forwarder that adds no header, yet it counted as home");
        }
    }

    #[test]
    fn a_page_behind_a_proxy_is_away_whatever_its_peer() {
        for (tag, reachable, extra) in [
            ("proxy-via", super::Reachable::at("127.0.0.1", ""), "Via: 1.1 edge\r\n"),
            ("proxy-forwarded-host", super::Reachable::at("127.0.0.1", ""), "X-Forwarded-Host: desk.example\r\n"),
            ("proxy-declared", super::Reachable::at("127.0.0.1", "").behind_a_proxy(true), ""),
        ] {
            let (surface, port, home) = a_door_for_pages(tag, reachable);
            let (signed, hello) = posted_from([127, 0, 0, 1], port, "/api/hello", None, extra, r#"{"launch":"launch"}"#);
            let token = hello["token"].as_str().unwrap_or_default().to_string();
            let (called, _) = posted_from([127, 0, 0, 1], port, "/api/call", Some(&token), extra, r#"{"type":"version"}"#);
            let level = surface.access.find(&token).map(|page| page.its_level());
            super::super::devices::lock_down(&home).unwrap();
            let held = surface.access.find(&token).unwrap().suspended_by_a_lockdown(&home);
            std::fs::remove_dir_all(&home).unwrap();
            assert!(signed.contains("200") && called.contains("200"), "the control failed for {tag}: {signed} {called}");
            assert_eq!(level, Some(crate::daemon::levels::Level::Admin), "an unlocked approved browser lacks full access: {tag}");
            assert!(held, "a proxied page escaped the away lockdown: {tag}");
        }
    }

    #[test]
    fn a_page_opened_after_the_disk_fell_under_the_floor_is_told() {
        use std::sync::Arc;
        let home = crate::storage::scratch::root().join(format!("page-told-low-disk-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        let layout = crate::storage::Layout::at(&home);
        let registry = crate::daemon::registry::Registry::new(home.clone(), crate::daemon::perm::Broker::new());
        let crossed = registry.look_at_the_disk(Some(1024 * 1024), 2048);
        let access = Arc::new(crate::daemon::browser::Access::new("launch".into(), crate::daemon::browser::UNREACHED_GRACE).at_home(&home));
        let token = access.exchange_launch_token("launch", "gate".into()).unwrap();
        let surface = crate::daemon::browser::Surface {
            mcp: Arc::new(crate::mcp::listen::Control::new(registry.clone(), layout.clone(), Default::default(), Default::default())),
            stores: Arc::new(crate::storage::stores::Roots::under_home(&layout)),
            registry, access, policy: Default::default(),
        };
        super::tell_a_new_page_what_the_daemon_warns(&surface, &token);
        let page = surface.access.find(&token).unwrap();
        let told = page.outbox().take_line(std::time::Duration::from_millis(200));
        std::fs::remove_dir_all(&home).unwrap();
        assert!(crossed.is_some(), "the control failed: the disk was not taken as under the floor");
        assert!(
            told.as_deref().is_some_and(|line| line.contains("\"notice\"") && line.contains("daemon.disk_free_floor_mb")),
            "a page opened after the disk fell under the floor was never told: {told:?}"
        );
    }

    #[test]
    fn lockdown_stops_an_already_open_away_stream_but_keeps_the_home_stream() {
        use std::io::BufRead;
        use std::sync::Arc;
        let mut leaked = Vec::new();
        for at_home in [false, true] {
            let home = crate::storage::scratch::root().join(format!("lockdown-stream-{}", crate::session::live::new_id()));
            std::fs::create_dir_all(&home).unwrap();
            let layout = crate::storage::Layout::at(&home);
            let registry = crate::daemon::registry::Registry::new(home.clone(), crate::daemon::perm::Broker::new());
            let access = Arc::new(crate::daemon::browser::Access::new("launch".into(), crate::daemon::browser::UNREACHED_GRACE).at_home(&home));
            let token = access.exchange_launch_token("launch", "gate".into()).unwrap();
            let browser = access.find(&token).unwrap();
            browser.unlock_this_page();
            browser.now_from(Some(if at_home { "127.0.0.1" } else { "8.8.8.8" }.parse().unwrap()));
            let surface = Arc::new(crate::daemon::browser::Surface {
                mcp: Arc::new(crate::mcp::listen::Control::new(registry.clone(), layout.clone(), Default::default(), Default::default())),
                stores: Arc::new(crate::storage::stores::Roots::under_home(&layout)),
                registry, access, policy: Default::default(),
            });
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            client.set_read_timeout(Some(std::time::Duration::from_secs(3))).unwrap();
            let mut server = super::Conn::Plain(listener.accept().unwrap().0);
            let stream_thread = std::thread::spawn({ let surface=surface.clone(); let browser=browser.clone(); move || super::stream_to(&mut server, &surface, &browser, &token) });
            let mut reader = std::io::BufReader::new(client.try_clone().unwrap());
            let mut line=String::new();
            loop { line.clear(); assert!(reader.read_line(&mut line).unwrap()>0); if line=="\r\n" { break; } }
            browser.outbox().push("before-lockdown\n".into());
            loop { line.clear(); assert!(reader.read_line(&mut line).unwrap()>0); if line.contains("before-lockdown") { break; } }
            crate::daemon::devices::lock_down(&home).unwrap();
            browser.outbox().push("after-lockdown\n".into());
            let mut got=false;
            while let Ok(n)={line.clear(); reader.read_line(&mut line)} { if n==0 {break;} else if line.contains("after-lockdown") {got=true;break;} }
            let _=client.shutdown(std::net::Shutdown::Both);stream_thread.join().unwrap();
            std::fs::remove_dir_all(&home).unwrap();
            eprintln!("open stream home={at_home}: output before lock received, after lock={got}");
            if got!=at_home {leaked.push(at_home);}
        }
        assert!(leaked.is_empty(), "lockdown output mismatch for home flags {leaked:?}");
    }

    #[test]
    fn which_port_was_bound_is_read_from_what_was_asked_for_and_what_was_got() {
        assert_eq!(
            Bound::of(1782, Some(1782)),
            Bound::Remembered,
            "a port bound straight from the recorded value was taken for a fallback"
        );
        assert_eq!(
            Bound::of(PREFERRED_PORT, Some(PREFERRED_PORT)),
            Bound::Remembered,
            "a recorded value that is also the ordinary port was not read as recorded"
        );
        assert_eq!(
            Bound::of(PREFERRED_PORT, None),
            Bound::Preferred,
            "the ordinary port with nothing recorded was not read as the ordinary one"
        );
        assert_eq!(
            Bound::of(1783, Some(1782)),
            Bound::Ascending,
            "a port past the recorded one was not read as reached by trying"
        );
        assert_eq!(
            Bound::of(1783, None),
            Bound::Ascending,
            "a port past the ordinary one was not read as reached by trying"
        );
    }

    fn reserve_port_fixture(bind: &str, ports: &[u16]) -> Result<Vec<std::net::TcpListener>, String> {
        ports.iter().map(|port| std::net::TcpListener::bind((bind, *port)).map_err(|why| format!("{bind}:{port} cannot be reserved: {why}"))).collect()
    }

    #[test]
    fn a_wildcard_holder_is_an_unavailable_port_fixture() {
        let held = match std::net::TcpListener::bind(("0.0.0.0", 0)) {
            Ok(held) => held,
            Err(why) => {
                crate::enforcement::stood_down("the wildcard port-fixture control", Some(&why.to_string()), "a host that permits a wildcard TCP listener");
                return;
            }
        };
        let port = held.local_addr().unwrap().port();
        let why = reserve_port_fixture("127.255.177.6", &[port]).expect_err("a wildcard holder must block the fixture");
        assert!(why.contains(&port.to_string()));
        let free = reserve_port_fixture("127.255.177.6", &[0]).expect("control: a kernel-chosen fixture is available");
        assert_ne!(free[0].local_addr().unwrap().port(), 0);
    }

    #[test]
    fn a_kernel_fallback_failure_names_the_address_that_actually_failed() {
        let bind = "::invalid";
        let why = super::bind_ascending_with_home(bind, "127.255.177.7".parse().unwrap()).unwrap_err();
        assert!(why.contains(&format!("kernel-chosen listener on {bind} could not bind")), "the loopback fallback error is attributed to both addresses: {why}");
        assert!(why.contains("operator") && why.contains("ss -ltnp") && why.contains("dashboard.port"));
    }

    #[test]
    fn occupied_preferred_ports_choose_the_next_highest_free_port() {
        use std::net::TcpListener;
        let bind = "127.255.177.6";
        let mut held = match reserve_port_fixture(bind, &[PREFERRED_PORT, PREFERRED_PORT + 1, PREFERRED_PORT + 2]) {
            Ok(held) => held,
            Err(why) => {
                crate::enforcement::stood_down("the exact preferred-port successor fixture", Some(&why), "a host with ports 1776 through 1778 available on an alternate loopback address");
                return;
            }
        };
        let first = held.remove(0);
        drop(held);
        let (second, how) = bind_ascending(bind, None).expect("search past the preferred port");
        assert_eq!(second.local_addr().unwrap().port(), PREFERRED_PORT + 1);
        assert_eq!(how, Bound::Ascending);
        let (third, how) = bind_ascending(bind, None).expect("search past both held ports");
        assert_eq!(third.local_addr().unwrap().port(), PREFERRED_PORT + 2);
        assert_eq!(how, Bound::Ascending);
        assert!(TcpListener::bind((bind, PREFERRED_PORT)).is_err());
        assert!(TcpListener::bind((bind, PREFERRED_PORT + 1)).is_err());
        assert!(TcpListener::bind((bind, PREFERRED_PORT + 2)).is_err());
        drop((first, second, third));
    }

    #[test]
    fn a_configured_zero_is_a_port_the_operator_asked_the_kernel_for() {
        let (listener, how) = bind_ascending(super::LOOPBACK, Some(0))
            .unwrap_or_else(|why| panic!("a port of zero must bind: {why}"));
        assert_eq!(
            how,
            Bound::Asked,
            "an operator who configured a port of zero is told every port the daemon \
             tries was taken"
        );
        let port = listener.local_addr().expect("the bound address").port();
        assert!(port > 0, "a port of zero bound port zero");
        drop(listener);

        assert_eq!(
            Bound::of(1783, None),
            Bound::Ascending,
            "a port nothing asked for reads as one the operator asked the kernel for"
        );
    }

    #[test]
    fn every_route_a_port_can_be_bound_by_has_a_name_that_reads_back() {
        for route in [
            Bound::Remembered,
            Bound::Preferred,
            Bound::Ascending,
            Bound::Asked,
            Bound::Kernel,
        ] {
            assert_eq!(
                Bound::parse(route.as_str()),
                Some(route),
                "`{}` does not read back as the route it names",
                route.as_str()
            );
        }
        assert_eq!(
            Bound::parse("something-else"),
            None,
            "a name no route carries was read as one"
        );
    }

    #[test]
    fn a_recorded_port_that_is_free_is_bound_and_reported_as_the_recorded_one() {
        let mut taken = Vec::new();
        let (free, listener, how) = loop {
            let free = std::net::TcpListener::bind(("127.0.0.1", 0))
                .expect("a port of the kernel's choosing")
                .local_addr()
                .expect("the bound address")
                .port();
            match bind_ascending("127.0.0.1", Some(free)) {
                Ok((listener, how)) => break (free, listener, how),
                Err(why) if why.contains("Address already in use") && taken.len() < 20 => {
                    taken.push(free)
                }
                Err(why) => panic!(
                    "the recorded port was free when chosen and could not be bound: {why}; \
                     ports another process took first: {}",
                    taken.iter().map(u16::to_string).collect::<Vec<_>>().join(", ")
                ),
            }
        };
        assert_eq!(
            listener.local_addr().expect("the bound address").port(),
            free,
            "the recorded port was free and something else was bound"
        );
        assert_eq!(
            how,
            Bound::Remembered,
            "the recorded port was bound first and is not reported as the recorded one"
        );
    }
}

#[cfg(test)]
mod home_network_tests {
    use super::{Reachable, Verdict, decide_for};
    use std::io::{Read, Write};

    fn at_home() -> Reachable {
        let names = crate::daemon::home_address::admitted_names("10.0.0.20".parse().unwrap(), Some("resolute-box"));
        Reachable::at("home", "").on_the_home_network("10.0.0.20".parse().unwrap(), names)
    }

    #[test]
    fn a_home_bind_admits_the_found_address_the_hostname_and_its_local_name_and_nothing_else() {
        let home = at_home();
        for admitted in ["10.0.0.20:1776", "resolute-box:1776", "RESOLUTE-BOX.local:1776", "127.0.0.1:1776", "localhost:1776"] {
            assert!(home.admits_host(admitted), "a home bind refused {admitted}");
        }
        for refused in ["home:1776", "home", "10.0.0.21:1776", "desk.example:1776", "resolute-box.example:1776"] {
            assert!(!home.admits_host(refused), "a home bind admitted {refused}");
        }
        let unfound = Reachable::at("home", "");
        assert!(unfound.admits_host("127.0.0.1:1776"), "a home bind that found no address refused loopback");
        for refused in ["home:1776", "10.0.0.20:1776", "resolute-box:1776"] {
            assert!(!unfound.admits_host(refused), "a home bind that found no address admitted {refused}");
        }
        let served = Reachable::at("home", "desk.example");
        assert!(served.admits_host("desk.example:1776"), "served_as stopped admitting its name under a home bind");
    }

    #[test]
    fn a_page_opened_by_the_home_name_may_post_from_that_name_and_not_from_another() {
        let home = at_home();
        let host = Some("resolute-box.local:1776");
        let posted = |origin: &str| decide_for(&home, "POST", "/api/hello", host, Some(origin), false);
        assert!(!matches!(posted("http://resolute-box.local:1776"), Verdict::RefusedOrigin | Verdict::RefusedHost), "the page's own Origin was refused");
        assert!(!matches!(posted("https://10.0.0.20:1776"), Verdict::RefusedOrigin | Verdict::RefusedHost), "the found address over https was refused as an Origin");
        assert!(matches!(posted("http://desk.example:1776"), Verdict::RefusedOrigin), "a foreign Origin was admitted");
    }

    #[test]
    fn a_tls_front_that_rewrote_the_host_is_told_how_to_pass_it_through() {
        let front = super::Reachable::at("127.0.0.1", "dash.example");
        for (host, origin) in [("127.0.0.1:1776", "https://dash.example"), ("dash.example", "https://dash.example:8443"), ("[::1]:1776", "https://dash.example")] {
            let said = super::origin_refusal(&front, Some(origin), Some(host));
            assert!(said.contains("proxy_set_header Host $http_host;") && said.contains("ProxyPreserveHost On"), "a front that sent Host {host} for a page at {origin} is not told how to pass the browser's Host through: {said}");
        }
        assert_eq!(super::origin_refusal(&front, Some("https://127.0.0.1:8443"), Some("127.0.0.1:1776")), super::TLS_FRONT_ON_LOOPBACK, "the control failed: a TLS front reached at a loopback address is no longer told to use a name");
        assert_eq!(super::origin_refusal(&front, None, Some("10.0.0.20:1776")), super::ORIGIN_NEEDED, "the control failed: a request with no Origin is no longer told to send one");
        assert_eq!(super::origin_refusal(&front, Some("https://elsewhere.example"), Some("elsewhere.example")), super::ORIGIN_NEEDED, "a foreign page whose Host matches its own Origin is told about a front");
        assert_eq!(super::origin_refusal(&front, Some("https://attacker.example"), Some("127.0.0.1:1776")), super::ORIGIN_NEEDED, "a page the dashboard does not answer to is told how to set up a front");
    }

    #[test]
    fn an_origin_on_another_port_of_an_admitted_name_is_not_the_dashboard() {
        let home = at_home();
        let host = Some("10.0.0.20:1776");
        let over_tls = |origin: &str| super::decide_over(&home, true, "POST", "/api/hello", host, Some(origin), false);
        for foreign in ["https://10.0.0.20:9090", "https://resolute-box.local:8443", "https://resolute-box", "https://10.0.0.20"] {
            assert!(matches!(over_tls(foreign), Verdict::RefusedOrigin), "an HTTPS service at {foreign} on this machine was admitted as the dashboard");
        }
        for own in ["https://10.0.0.20:1776", "https://resolute-box.local:1776"] {
            assert!(!matches!(over_tls(own), Verdict::RefusedOrigin | Verdict::RefusedHost), "the dashboard's own https origin {own} was refused");
        }
        let plain = |origin: &str| decide_for(&home, "POST", "/api/hello", host, Some(origin), false);
        assert!(matches!(plain("http://10.0.0.20:8080"), Verdict::RefusedOrigin), "a page on another port was admitted over plain HTTP");
        assert!(!matches!(plain("http://10.0.0.20:1776"), Verdict::RefusedOrigin | Verdict::RefusedHost), "the control: the dashboard's own plain origin was refused");
        let front = Reachable::at("127.0.0.1", "dash.example");
        let fronted = |host: &str, origin: &str| decide_for(&front, "POST", "/api/hello", Some(host), Some(origin), false);
        assert!(!matches!(fronted("dash.example", "https://dash.example"), Verdict::RefusedOrigin | Verdict::RefusedHost), "the control: a TLS front on its served_as name was refused");
        assert!(!matches!(fronted("dash.example:8443", "https://dash.example:8443"), Verdict::RefusedOrigin | Verdict::RefusedHost), "the control: a TLS front on a port of its own was refused");
        assert!(matches!(fronted("dash.example:8443", "https://dash.example:9443"), Verdict::RefusedOrigin), "a page on another port of the TLS front's name was admitted");
    }

    fn answered(address: &str, port: u16, host: &str) -> String {
        let mut stream = std::net::TcpStream::connect((address, port)).unwrap();
        stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        write!(stream, "GET / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").unwrap();
        let mut said = String::new();
        let _ = stream.read_to_string(&mut said);
        said.lines().next().unwrap_or_default().to_string()
    }

    #[test]
    fn an_explicit_home_port_keeps_its_port_when_only_the_home_address_is_occupied() {
        let address: std::net::IpAddr = "127.255.177.8".parse().unwrap();
        let control = std::net::TcpListener::bind((super::LOOPBACK, 0)).unwrap();
        let occupied = control.local_addr().unwrap().port();
        drop(control);
        let held = match std::net::TcpListener::bind((address, occupied)) {
            Ok(held) => held,
            Err(why) => {
                crate::enforcement::stood_down("a stand-in home address for an explicit port collision", Some(&why.to_string()), "a host that routes alternate 127/8 addresses to loopback");
                return;
            }
        };
        let log = std::sync::Arc::new(super::DaemonLog::stderr_only());
        let reachable = Reachable::at("home", "").on_the_home_network(address, vec![address.to_string()]);
        let server = super::serve_where(&reachable, Some(occupied), log, None).unwrap();
        let actual = server.port;
        let home = server.home;
        let response = answered(super::LOOPBACK, actual, &format!("{}:{actual}", super::LOOPBACK));
        drop(server);
        drop(held);
        assert_eq!(actual, occupied);
        assert_eq!(home, None);
        assert!(response.contains("200"));
    }

    #[test]
    fn a_home_address_that_frees_after_the_start_is_served_without_a_restart() {
        let address: std::net::IpAddr = "127.255.177.9".parse().unwrap();
        let control = std::net::TcpListener::bind((super::LOOPBACK, 0)).unwrap();
        let occupied = control.local_addr().unwrap().port();
        drop(control);
        let held = match std::net::TcpListener::bind((address, occupied)) {
            Ok(held) => held,
            Err(why) => {
                crate::enforcement::stood_down("a stand-in home address that frees after the start", Some(&why.to_string()), "a host that routes alternate 127/8 addresses to loopback");
                return;
            }
        };
        let log = std::sync::Arc::new(super::DaemonLog::stderr_only());
        let reachable = Reachable::at("home", "").on_the_home_network(address, vec![address.to_string()]);
        let server = super::serve_where(&reachable, Some(occupied), log, None).unwrap();
        let started_home = server.home;
        drop(held);
        let host = format!("{address}:{occupied}");
        let until = std::time::Instant::now() + super::HOME_BIND_RETRY * 5;
        let mut served = None;
        while served.is_none() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(200));
            served = std::net::TcpStream::connect((address, occupied)).ok().map(|_| answered(&address.to_string(), occupied, &host));
        }
        drop(server);
        std::thread::sleep(super::HOME_BIND_RETRY + std::time::Duration::from_millis(500));
        let released = std::net::TcpListener::bind((address, occupied)).is_ok();
        assert_eq!(started_home, None, "the control failed: the home address was served although it was occupied at the start");
        assert!(served.is_some(), "the home-network address freed after the start was never served; the dashboard stayed on this machine only until a restart");
        assert!(released, "the home-network listener that came up late outlived the dashboard that started it");
    }

    #[test]
    fn an_automatic_home_bind_skips_ports_occupied_only_on_the_home_address() {
        let address: std::net::IpAddr = "127.255.177.7".parse().unwrap();
        let (control, _) = super::bind_ascending(super::LOOPBACK, None).unwrap();
        let occupied = control.local_addr().unwrap().port();
        drop(control);
        let held = match std::net::TcpListener::bind((address, occupied)) {
            Ok(held) => held,
            Err(why) => {
                crate::enforcement::stood_down("a stand-in home address for a port collision", Some(&why.to_string()), "a host that routes alternate 127/8 addresses to loopback");
                return;
            }
        };
        let expected = super::ports_to_try(None).into_iter().filter(|port| *port > occupied).find(|port| {
            let Ok(first) = std::net::TcpListener::bind((super::LOOPBACK, *port)) else { return false; };
            let free = std::net::TcpListener::bind((address, *port)).is_ok();
            drop(first);
            free
        });
        let Some(expected) = expected else {
            crate::enforcement::stood_down("a successor dashboard port free on both addresses", Some("no higher candidate can be reserved on both addresses"), "a host with a free dashboard candidate after the first loopback port");
            return;
        };
        let log = std::sync::Arc::new(super::DaemonLog::stderr_only());
        let reachable = Reachable::at("home", "").on_the_home_network(address, vec![address.to_string()]);
        let server = super::serve_where(&reachable, None, log, None).unwrap();
        let port = server.port;
        let home = server.home;
        let loopback = answered(super::LOOPBACK, port, &format!("{}:{port}", super::LOOPBACK));
        let network = home.map(|_| answered(&address.to_string(), port, &format!("{address}:{port}")));
        let moved = if port < occupied {
            Some(format!("a candidate below the previously first available port {occupied} became available: {port}"))
        } else if port != expected {
            let first = std::net::TcpListener::bind((super::LOOPBACK, expected));
            let second = std::net::TcpListener::bind((address, expected));
            match (first, second) {
                (Ok(_), Ok(_)) => None,
                (first, second) => Some(format!("the previously free successor {expected} moved: loopback={first:?}, home={second:?}")),
            }
        } else {
            None
        };
        drop(server);
        drop(held);
        eprintln!("home collision at {address}:{occupied}; next common free {expected}; bound {port}, home={home:?}");
        assert_eq!(home, Some(address));
        assert!(loopback.contains("200"));
        assert!(network.unwrap().contains("200"));
        if let Some(why) = moved {
            crate::enforcement::stood_down("the automatic dashboard port-order fixture", Some(&why), "a host with stable dashboard candidate occupancy during the socket gate");
            return;
        }
        assert_eq!(port, expected);
    }

    #[test]
    fn a_home_bind_listens_on_loopback_and_on_the_found_address_at_one_port() {
        let path = crate::storage::scratch::root().join(format!("home-bind-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let log = std::sync::Arc::new(super::DaemonLog::open(&path, false).unwrap());
        let second: std::net::IpAddr = "127.0.0.2".parse().unwrap();
        let reachable = Reachable::at("home", "").on_the_home_network(second, vec!["127.0.0.2".to_string(), "resolute-box".to_string()]);
        let server = match super::serve_where(&reachable, Some(0), log, None) {
            Ok(server) => server,
            Err(why) if why.contains("127.0.0.2") => {
                let _ = std::fs::remove_file(&path);
                crate::enforcement::stood_down("a second listener on a stand-in home address", Some(&why), "a host that routes 127.0.0.2 to loopback");
                return;
            }
            Err(why) => panic!("a home bind did not serve: {why}"),
        };
        let port = server.port;
        assert_eq!(server.bind, super::LOOPBACK, "a home bind did not listen first on loopback");
        assert_eq!(server.home, Some(second), "a home bind did not say it listens on the found address");
        let loopback = answered("127.0.0.1", port, &format!("127.0.0.1:{port}"));
        let home = answered("127.0.0.2", port, &format!("resolute-box:{port}"));
        let foreign = answered("127.0.0.2", port, &format!("desk.example:{port}"));
        drop(server);
        let _ = std::fs::remove_file(&path);
        assert!(loopback.contains("200"), "loopback was not answered: {loopback}");
        assert!(home.contains("200"), "the found address was not answered by the hostname: {home}");
        assert!(foreign.contains("403"), "the found address answered a name it does not admit: {foreign}");
    }

    #[test]
    fn a_home_bind_with_no_address_says_why_and_what_to_set_and_a_changed_one_is_logged() {
        let root = crate::storage::scratch::root().join(format!("home-start-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let log = super::DaemonLog::open(&root.join("daemon.log"), false).unwrap();
        let unfound = super::on_the_home_network_if_asked(Reachable::at("home", ""), Err("this machine has no IPv4 default route".to_string()), Some("resolute-box"), Some(&root), &log);
        let found = |address: &str| crate::daemon::home_address::Found { interface: "eth0".to_string(), address: address.parse().unwrap() };
        let first = super::on_the_home_network_if_asked(Reachable::at("home", ""), Ok(found("10.0.0.20")), Some("resolute-box"), Some(&root), &log);
        let moved = super::on_the_home_network_if_asked(Reachable::at("home", ""), Ok(found("10.0.0.31")), Some("resolute-box"), Some(&root), &log);
        let explicit = super::on_the_home_network_if_asked(Reachable::at("10.0.0.20", ""), Ok(found("10.0.0.31")), Some("resolute-box"), Some(&root), &log);
        drop(log);
        let written = std::fs::read_to_string(root.join("daemon.log")).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(unfound.home, None);
        assert!(written.contains("no IPv4 default route") && written.contains("resolute config set dashboard.bind"), "the log does not say why or what to set: {written}");
        assert_eq!(first.home.as_ref().map(|home| home.address), Some("10.0.0.20".parse().unwrap()));
        assert!(first.admits_host("resolute-box.local:1776"));
        assert_eq!(moved.home.as_ref().map(|home| home.address), Some("10.0.0.31".parse().unwrap()));
        assert_eq!(written.matches("changed from 10.0.0.20 to 10.0.0.31").count(), 1, "a changed address was not logged once: {written}");
        assert_eq!(explicit.home, None, "an explicit address was given a home network it did not ask for");
        assert!(!explicit.admits_host("resolute-box:1776"), "an explicit address admitted the hostname");
    }
}

#[cfg(test)]
mod download_receipt_tests {
    #[test]
    fn a_file_that_ends_before_its_advertised_length_leaves_bytes_unsent() {
        let mut sent = Vec::new();
        let left = super::send_what_was_advertised(&mut std::io::Cursor::new(vec![7u8; 10]), 20, |part| {
            sent.extend_from_slice(part);
            Ok(())
        })
        .unwrap();
        assert_eq!((left, sent.len()), (10, 10), "a file that shrank after its length was advertised reads as wholly sent");
        let mut whole = Vec::new();
        let left = super::send_what_was_advertised(&mut std::io::Cursor::new(vec![7u8; 70000]), 70000, |part| {
            whole.extend_from_slice(part);
            Ok(())
        })
        .unwrap();
        assert_eq!((left, whole.len()), (0, 70000), "control: a whole file across more than one buffer is not sent whole");
    }
}
