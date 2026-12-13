use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;

use crate::storage::Layout;
use crate::storage::perms::{Class, Policy};

use super::log::DaemonLog;

pub const DEFAULT_BIND: &str = "127.0.0.1";

pub const SECRET_HEADER: &str = "x-telegram-bot-api-secret-token";

pub const MAX_HEAD_BYTES: usize = 8 * 1024;

pub const MAX_BODY_BYTES: usize = 64 * 1024;

pub const READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

pub static DEFAULT_ALLOWED_IPS: &[&str] = &[
    "149.154.160.0/20",
    "91.108.4.0/22",
    "127.0.0.1/32",
    "::1/128",
];

pub static TELEGRAM_PUBLIC_PORTS: &[u16] = &[443, 80, 88, 8443];

pub const SECRET_MAX_LEN: usize = 256;

pub fn secret_is_valid(secret: &str) -> Result<(), String> {
    if secret.is_empty() || secret.len() > SECRET_MAX_LEN {
        return Err(format!(
            "`[platforms.telegram] webhook_secret` is {} characters and Telegram accepts 1 to \
             {SECRET_MAX_LEN}. Shorten it, or remove the key and one is generated for you.",
            secret.len()
        ));
    }
    if let Some(bad) = secret
        .chars()
        .find(|c| !(c.is_ascii_alphanumeric() || *c == '_' || *c == '-'))
    {
        return Err(format!(
            "`[platforms.telegram] webhook_secret` contains `{bad}`, which Telegram does not \
             accept: the secret may hold only letters, digits, `_` and `-`. Remove the key and \
             one is generated for you."
        ));
    }
    Ok(())
}

pub fn secret_path(layout: &Layout) -> std::path::PathBuf {
    layout
        .root()
        .join("platforms")
        .join("telegram-webhook-secret")
}

fn generated_secret(layout: &Layout) -> Result<String, String> {
    let path = secret_path(layout);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    crate::storage::atomic::update(&path, Policy::new(crate::config::edit::SECRET_MODE), Class::Data, |held| {
        let held = held.trim().to_string();
        if secret_is_valid(&held).is_ok() {
            return Ok((held.clone(), held));
        }
        let fresh = crate::mcp::tokens::random_hex_32()
            .map_err(std::io::Error::other)?;
        Ok((fresh.clone(), fresh))
    })
    .map_err(|e| format!("{}: {e}", path.display()))
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn path_for(agent: &str, secret: &str) -> String {
    let digest = crate::events::log::sha256_hex(format!("{agent}:{secret}").as_bytes());
    format!("/telegram/{}-{}", slug(agent), &digest[..16])
}

fn slug(agent: &str) -> String {
    let mut out = String::with_capacity(agent.len());
    for ch in agent.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "agent".to_string()
    } else {
        trimmed
    }
}

pub fn public_url(base: &str, path: &str) -> Result<String, String> {
    let base = base.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err(
            "`[platforms.telegram] webhook_url` is not set, and webhook mode needs the public \
             HTTPS address Telegram should deliver to. Set it, or set `mode = \"long_polling\"`."
                .to_string(),
        );
    }
    let Some(authority) = base.strip_prefix("https://") else {
        return Err(format!(
            "`[platforms.telegram] webhook_url` is `{base}` and Telegram delivers only to \
             `https://` with a valid certificate. Put TLS in front of the receiver and give the \
             HTTPS address here."
        ));
    };
    let after_host = authority.rsplit_once(']').map(|(_, rest)| rest);
    let port_part = after_host
        .unwrap_or(authority)
        .rsplit_once(':')
        .map(|(_, port)| port)
        .and_then(|port| port.split('/').next())
        .filter(|port| !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()));
    if let Some(port) = port_part {
        let parsed: u16 = port.parse().unwrap_or(0);
        if !TELEGRAM_PUBLIC_PORTS.contains(&parsed) {
            return Err(format!(
                "`[platforms.telegram] webhook_url` names port {parsed}, and Telegram delivers \
                 only to ports {}. Put the receiver behind one of those, or drop the port and \
                 use 443.",
                TELEGRAM_PUBLIC_PORTS
                    .iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
    Ok(format!("{base}{path}"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cidr {
    addr: IpAddr,
    bits: u8,
}

impl Cidr {
    pub fn parse(raw: &str) -> Result<Cidr, String> {
        let raw = raw.trim();
        let (host, bits) = match raw.rsplit_once('/') {
            Some((host, bits)) => {
                let bits: u8 = bits.parse().map_err(|_| {
                    format!("`{raw}` is not an address or a range: `{bits}` is not a prefix length")
                })?;
                (host, Some(bits))
            }
            None => (raw, None),
        };
        let addr: IpAddr = host
            .parse()
            .map_err(|_| format!("`{raw}` is not an address or a range: `{host}` is not an IP"))?;
        let full = if addr.is_ipv4() { 32 } else { 128 };
        let bits = bits.unwrap_or(full);
        if bits > full {
            return Err(format!(
                "`{raw}` has a /{bits} prefix and an {} address only has {full} bits",
                if addr.is_ipv4() { "IPv4" } else { "IPv6" }
            ));
        }
        Ok(Cidr { addr, bits })
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.addr, normalize(ip)) {
            (IpAddr::V4(net), IpAddr::V4(other)) => {
                prefix_match(&net.octets(), &other.octets(), self.bits)
            }
            (IpAddr::V6(net), IpAddr::V6(other)) => {
                prefix_match(&net.octets(), &other.octets(), self.bits)
            }
            _ => false,
        }
    }
}

fn normalize(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        other => other,
    }
}

fn prefix_match(net: &[u8], other: &[u8], bits: u8) -> bool {
    let whole = (bits / 8) as usize;
    if net[..whole] != other[..whole] {
        return false;
    }
    let remainder = bits % 8;
    if remainder == 0 {
        return true;
    }
    let mask = 0xffu8 << (8 - remainder);
    net[whole] & mask == other[whole] & mask
}

pub fn source_permitted(allowed: &[Cidr], peer: IpAddr) -> bool {
    allowed.iter().any(|cidr| cidr.contains(peer))
}

pub fn delivery_source(peer: IpAddr, trusted: &[Cidr], forwarded: Option<&str>) -> Option<IpAddr> {
    if !trusted.iter().any(|cidr| cidr.contains(peer)) { return Some(peer); }
    let chain = forwarded?;
    let addresses = chain.split(',').map(|raw| raw.trim().parse::<IpAddr>()).collect::<Result<Vec<_>, _>>().ok()?;
    addresses.into_iter().rev().find(|address| !trusted.iter().any(|cidr| cidr.contains(*address)))
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub bind: String,
    pub port: u16,
    pub url: String,
    pub secret: String,
    pub operator_set_secret: bool,
    pub allowed_ips: Vec<Cidr>,
    pub trusted_proxies: Vec<Cidr>,
}

impl Settings {
    pub fn from_config(
        cfg: Option<&crate::config::Config>,
        layout: &Layout,
    ) -> Result<Settings, String> {
        let string = |key: &str| {
            cfg.and_then(|c| c.get(key))
                .and_then(|entry| entry.node.as_str())
                .map(str::to_string)
                .filter(|value| !value.trim().is_empty())
        };

        let port = cfg
            .and_then(|c| c.get("platforms.telegram.webhook_port"))
            .and_then(|entry| entry.node.as_integer())
            .and_then(|port| u16::try_from(port).ok())
            .ok_or_else(|| {
                "`[platforms.telegram] mode = \"webhook\"` needs `webhook_port`, the port the \
                 receiver listens on. Set it, or set `mode = \"long_polling\"`."
                    .to_string()
            })?;

        let url = string("platforms.telegram.webhook_url").unwrap_or_default();
        public_url(&url, "/")?;

        let operator = string("platforms.telegram.webhook_secret");
        if let Some(secret) = &operator {
            secret_is_valid(secret)?;
        }
        let operator_set_secret = operator.is_some();
        let secret = match operator {
            Some(secret) => secret,
            None => generated_secret(layout)?,
        };

        let configured: Option<Vec<String>> = cfg
            .and_then(|c| c.get("platforms.telegram.webhook_allowed_ips"))
            .and_then(|entry| entry.node.as_array())
            .map(|values| {
                values
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            });
        let allowed_ips = match configured {
            Some(list) => list
                .iter()
                .map(|raw| {
                    Cidr::parse(raw).map_err(|detail| {
                        format!("`[platforms.telegram] webhook_allowed_ips`: {detail}")
                    })
                })
                .collect::<Result<Vec<_>, _>>()?,
            None => DEFAULT_ALLOWED_IPS
                .iter()
                .map(|raw| Cidr::parse(raw).expect("the built-in ranges parse"))
                .collect(),
        };

        let trusted_proxies = cfg
            .and_then(|c| c.get("platforms.telegram.webhook_trusted_proxies"))
            .and_then(|entry| entry.node.as_array())
            .into_iter().flatten()
            .map(|value| Cidr::parse(value.as_str().unwrap_or("")).map_err(|why| format!("`platforms.telegram.webhook_trusted_proxies`: {why}")))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Settings {
            bind: string("platforms.telegram.webhook_bind")
                .unwrap_or_else(|| DEFAULT_BIND.to_string()),
            port,
            url,
            secret,
            operator_set_secret,
            allowed_ips,
            trusted_proxies,
        })
    }

    pub fn url_for(&self, agent: &str) -> Result<String, String> {
        public_url(&self.url, &path_for(agent, &self.secret))
    }
}

pub struct Delivery {
    pub update: crate::agents::telegram::Update,
    pub receipt: std::sync::mpsc::SyncSender<bool>,
}

pub struct Route {
    pub agent: String,
    pub path: String,
    pub updates: Sender<Delivery>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Accept { agent: String },
    Forbidden,
    BadMethod,
    NotFound,
    Unauthorized,
    TooLarge,
    NotArmed,
    BadFraming,
}

impl Decision {
    pub fn status(&self) -> (u16, &'static str) {
        match self {
            Decision::Accept { .. } => (200, "OK"),
            Decision::BadMethod => (405, "Method Not Allowed"),
            Decision::Forbidden => (403, "Forbidden"),
            Decision::NotFound => (404, "Not Found"),
            Decision::Unauthorized => (401, "Unauthorized"),
            Decision::TooLarge => (413, "Payload Too Large"),
            Decision::NotArmed => (503, "Service Unavailable"),
            Decision::BadFraming => (400, "Bad Request"),
        }
    }

    pub fn wants_body(&self) -> bool {
        matches!(self, Decision::Accept { .. })
    }
}

#[derive(Clone, Debug, Default)]
pub struct Head {
    pub method: String,
    pub path: String,
    pub secret: Option<String>,
    pub content_length: usize,
    pub forwarded_for: Option<String>,
    pub framing: Option<&'static str>,
}

pub fn decide(
    routes: &[Route],
    allowed_ips: &[Cidr],
    secret: &str,
    peer: IpAddr,
    head: &Head,
    armed: impl Fn(&str) -> bool,
) -> Decision {
    if !source_permitted(allowed_ips, peer) {
        return Decision::Forbidden;
    }
    if !head.method.eq_ignore_ascii_case("POST") {
        return Decision::BadMethod;
    }
    let path = head.path.split('?').next().unwrap_or(&head.path);
    let Some(route) = routes.iter().find(|route| route.path == path) else {
        return Decision::NotFound;
    };
    let presented = head.secret.as_deref().unwrap_or("");
    if !constant_time_eq(presented.as_bytes(), secret.as_bytes()) {
        return Decision::Unauthorized;
    }
    if head.framing.is_some() {
        return Decision::BadFraming;
    }
    if head.content_length > MAX_BODY_BYTES {
        return Decision::TooLarge;
    }
    if !armed(&route.agent) {
        return Decision::NotArmed;
    }
    Decision::Accept {
        agent: route.agent.clone(),
    }
}

pub struct Receiver {
    stop: Arc<AtomicBool>,
    pub local_addr: SocketAddr,
}

impl Receiver {
    pub fn stop(&self) {
        if self.stop.swap(true, Ordering::SeqCst) {
            return;
        }
        let _ = std::net::TcpStream::connect(self.local_addr);
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn serve(
    settings: &Settings,
    routes: Vec<Route>,
    layout: Layout,
    log: Arc<DaemonLog>,
) -> Result<Receiver, String> {
    let listener = TcpListener::bind((settings.bind.as_str(), settings.port)).map_err(|e| {
        format!(
            "cannot bind the Telegram webhook receiver on {}:{}: {e}. Change \
             `[platforms.telegram] webhook_bind` or `webhook_port`, or set \
             `mode = \"long_polling\"`.",
            settings.bind, settings.port
        )
    })?;
    let local_addr = listener
        .local_addr()
        .map_err(|e| format!("the webhook receiver bound and has no address: {e}"))?;
    let stop = Arc::new(AtomicBool::new(false));

    let flag = stop.clone();
    let allowed = settings.allowed_ips.clone();
    let trusted_proxies = settings.trusted_proxies.clone();
    let secret = settings.secret.clone();
    let spawned = std::thread::Builder::new()
        .name("telegram-webhook".to_string())
        .spawn(move || {
            let mut refusals = super::accept::Refusals::on("the Telegram webhook receiver");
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
                handle_connection(stream, &routes, &allowed, &trusted_proxies, &secret, &layout, &log);
            }
        });
    if let Err(err) = spawned {
        return Err(format!("the webhook receiver did not start: {err}"));
    }
    Ok(Receiver { stop, local_addr })
}

fn handle_connection(
    mut stream: TcpStream,
    routes: &[Route],
    allowed: &[Cidr],
    trusted_proxies: &[Cidr],
    secret: &str,
    layout: &Layout,
    log: &DaemonLog,
) {
    let peer = match stream.peer_addr() {
        Ok(addr) => addr.ip(),
        Err(_) => return,
    };

    if !source_permitted(allowed, peer) && !trusted_proxies.iter().any(|cidr| cidr.contains(peer)) {
        log.write(&format!("telegram webhook: refused a delivery from {peer}"));
        respond(&mut stream, &Decision::Forbidden);
        return;
    }

    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let by = std::time::Instant::now() + A_DELIVERY_ARRIVES_WITHIN;
    let Some((head, prefetched)) = read_head(&mut stream, by) else {
        return;
    };
    let Some(peer) = delivery_source(peer, trusted_proxies, head.forwarded_for.as_deref()) else {
        respond(&mut stream, &Decision::Forbidden);
        return;
    };

    let decision =
        decide(
            routes,
            allowed,
            secret,
            peer,
            &head,
            |agent| crate::daemon::platforms::takes_messages(layout, agent),
        );

    if !decision.wants_body() {
        match &decision {
            Decision::Unauthorized => log.write(&format!(
                "telegram webhook: a delivery to {} carried no valid secret token",
                head.path
            )),
            Decision::NotFound => log.write(&format!(
                "telegram webhook: no agent is registered at {}",
                head.path
            )),
            Decision::NotArmed => log.write(&format!(
                "telegram webhook: a delivery to {} is refused because its agent is not receiving messages",
                head.path
            )),
            Decision::BadFraming => log.write(&format!(
                "telegram webhook: refused a delivery to {} whose framing it does not read: {}",
                head.path,
                head.framing.unwrap_or_default()
            )),
            Decision::TooLarge => log.write(&format!(
                "telegram webhook: a {}-byte delivery to {} is over the {MAX_BODY_BYTES}-byte cap",
                head.content_length, head.path
            )),
            _ => {}
        }
        respond(&mut stream, &decision);
        return;
    }

    let Decision::Accept { agent } = &decision else {
        return;
    };
    let body = match read_body(&mut stream, prefetched, head.content_length, by) {
        Ok(body) => body,
        Err(Some(received)) => {
            log.write(&format!(
                "telegram webhook: a delivery to {} closed after {received} of its {} bytes; it was not answered, so Telegram will send it again",
                head.path, head.content_length
            ));
            return;
        }
        Err(None) => return,
    };

    let parsed = serde_json::from_slice::<serde_json::Value>(&body)
        .map_err(|e| e.to_string())
        .and_then(|value| crate::agents::telegram::update_from_webhook(&value));
    let updates = match parsed {
        Ok(updates) => updates,
        Err(detail) => {
            respond(&mut stream, &decision);
            log.error(&format!(
                "telegram webhook: a delivery for `{agent}` could not be read: {detail}"
            ));
            return;
        }
    };
    let Some(route) = routes.iter().find(|route| &route.agent == agent) else {
        respond(&mut stream, &Decision::NotArmed);
        log.error(&format!(
            "telegram webhook: `{agent}` has no route to hand a delivery to; Telegram was asked to send it again."
        ));
        return;
    };
    for update in updates {
        if !update.wakes_an_agent() && update.press.is_none() {
            continue;
        }
        let (receipt, confirmed) = std::sync::mpsc::sync_channel(1);
        if route.updates.send(Delivery { update, receipt }).is_err() {
            respond(&mut stream, &Decision::NotArmed);
            log.error(&format!(
                "telegram webhook: `{agent}` is no longer receiving; Telegram was asked to send the delivery again."
            ));
            return;
        }
        let remaining = by.saturating_duration_since(std::time::Instant::now());
        if !confirmed.recv_timeout(remaining).is_ok_and(|durable| durable) {
            respond(&mut stream, &Decision::NotArmed);
            log.error(&format!("telegram webhook: `{agent}` did not durably take the delivery; Telegram was asked to send it again."));
            return;
        }
    }
    respond(&mut stream, &decision);
}

const A_DELIVERY_ARRIVES_WITHIN: std::time::Duration = std::time::Duration::from_secs(10);

fn within(stream: &TcpStream, by: std::time::Instant) -> Option<()> {
    let left = by.checked_duration_since(std::time::Instant::now()).filter(|left| !left.is_zero())?;
    stream.set_read_timeout(Some(left.min(READ_TIMEOUT))).ok()
}

fn read_head(stream: &mut TcpStream, by: std::time::Instant) -> Option<(Head, Vec<u8>)> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 2048];
    loop {
        within(stream, by)?;
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.len() > MAX_HEAD_BYTES {
            return None;
        }
        let mut headers = [httparse::EMPTY_HEADER; 32];
        let mut request = httparse::Request::new(&mut headers);
        match request.parse(&buffer).ok()? {
            httparse::Status::Complete(at) => {
                let mut head = Head {
                    method: request.method?.to_string(),
                    path: request.path?.to_string(),
                    ..Head::default()
                };
                let mut lengths = 0;
                for header in request.headers.iter() {
                    if header.name.eq_ignore_ascii_case(SECRET_HEADER) {
                        head.secret = std::str::from_utf8(header.value).ok().map(str::to_string);
                    } else if header.name.eq_ignore_ascii_case("x-forwarded-for") {
                        if head.forwarded_for.is_some() { return None; }
                        head.forwarded_for = Some(std::str::from_utf8(header.value).ok()?.to_string());
                    } else if header.name.eq_ignore_ascii_case("transfer-encoding") {
                        head.framing = Some(super::dashboard::CHUNKED_UNREAD);
                    } else if header.name.eq_ignore_ascii_case("content-length") {
                        lengths += 1;
                        if lengths > 1 {
                            head.framing = Some(super::dashboard::TWO_LENGTHS);
                        }
                        match std::str::from_utf8(header.value).ok().and_then(|v| v.trim().parse().ok()) {
                            Some(length) => head.content_length = length,
                            None => {
                                head.content_length = 0;
                                head.framing.get_or_insert(super::dashboard::LENGTH_NOT_A_NUMBER);
                            }
                        }
                    }
                }
                return Some((head, buffer[at..].to_vec()));
            }
            httparse::Status::Partial => continue,
        }
    }
}

fn read_body(stream: &mut TcpStream, mut body: Vec<u8>, content_length: usize, by: std::time::Instant) -> Result<Vec<u8>, Option<usize>> {
    let mut chunk = [0u8; 4096];
    while body.len() < content_length {
        within(stream, by).ok_or(None)?;
        let read = stream.read(&mut chunk).map_err(|_| None)?;
        if read == 0 {
            return Err(Some(body.len()));
        }
        body.extend_from_slice(&chunk[..read]);
        if body.len() > MAX_BODY_BYTES {
            return Err(None);
        }
    }
    body.truncate(content_length);
    Ok(body)
}

fn respond(stream: &mut TcpStream, decision: &Decision) {
    let (code, reason) = decision.status();
    let _ = stream.write_all(
        format!("HTTP/1.1 {code} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .as_bytes(),
    );
    let _ = stream.flush();
    let _ = stream.shutdown(std::net::Shutdown::Write);
    take_what_already_arrived(stream);
}

pub(crate) fn take_what_already_arrived(stream: &mut TcpStream) {
    if stream.set_nonblocking(true).is_err() {
        return;
    }
    let mut unread = [0u8; 16 * 1024];
    let mut taken = 0;
    while taken <= MAX_BODY_BYTES {
        match stream.read(&mut unread) {
            Ok(0) | Err(_) => break,
            Ok(read) => taken += read,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn the_generated_webhook_secret_is_private_whatever_mode_the_data_files_take() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("webhook-secret-mode-{}", crate::session::live::new_id()));
        let layout = Layout::at(&root);
        let made = generated_secret(&layout).unwrap();
        let made_mode = std::fs::metadata(secret_path(&layout)).unwrap().permissions().mode() & 0o777;
        let kept = generated_secret(&layout).unwrap();
        let kept_mode = std::fs::metadata(secret_path(&layout)).unwrap().permissions().mode() & 0o777;
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(made, kept, "the control failed: the secret was not kept");
        assert_eq!(made_mode, 0o600, "the webhook secret was made readable beyond its owner under a 0640 data mode");
        assert_eq!(kept_mode, 0o600, "the webhook secret became readable beyond its owner when it was kept under a 0640 data mode");
    }

    #[test]
    fn a_receiver_stopped_then_dropped_dials_its_own_port_once() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let receiver = Receiver { stop: Arc::new(AtomicBool::new(false)), local_addr: listener.local_addr().unwrap() };
        receiver.stop();
        drop(receiver);
        let mut dialed = 0;
        while listener.accept().is_ok() {
            dialed += 1;
        }
        assert_eq!(dialed, 1, "a receiver stopped and then dropped dialed its port {dialed} times; the second dial can reach whatever holds that port by then");
    }

    fn route(agent: &str, path: &str) -> (Route, mpsc::Receiver<Delivery>) {
        let (tx, rx) = mpsc::channel();
        (
            Route {
                agent: agent.to_string(),
                path: path.to_string(),
                updates: tx,
            },
            rx,
        )
    }

    fn head(path: &str, secret: Option<&str>) -> Head {
        Head {
            method: "POST".into(),
            path: path.into(),
            secret: secret.map(str::to_string),
            content_length: 128,
            forwarded_for: None,
            framing: None,
        }
    }

    fn cidrs(raw: &[&str]) -> Vec<Cidr> {
        raw.iter().map(|r| Cidr::parse(r).unwrap()).collect()
    }

    #[test]
    fn a_generated_secret_is_one_telegram_accepts() {
        let secret = crate::mcp::tokens::random_hex_32().unwrap();
        assert_eq!(secret_is_valid(&secret), Ok(()));
    }

    #[test]
    fn a_secret_telegram_would_refuse_is_refused_here_with_the_reason() {
        let colon = secret_is_valid("has:a:colon").unwrap_err();
        assert!(colon.contains('`'), "{colon}");
        assert!(colon.contains("letters, digits"), "{colon}");
        assert!(colon.contains("one is generated for you"), "{colon}");

        let empty = secret_is_valid("").unwrap_err();
        assert!(empty.contains("1 to 256"), "{empty}");
        let long = secret_is_valid(&"a".repeat(257)).unwrap_err();
        assert!(long.contains("257 characters"), "{long}");
    }

    #[test]
    fn the_comparison_does_not_stop_at_the_first_difference() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
        assert!(!constant_time_eq(b"", b"a"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn the_path_is_not_derivable_from_the_agent_name_alone() {
        let a = path_for("scout", "secret-one");
        let b = path_for("scout", "secret-two");
        assert_ne!(a, b);
        assert!(a.starts_with("/telegram/scout-"), "{a}");
        let suffix = a.rsplit('-').next().unwrap();
        assert_eq!(suffix.len(), 16);
        assert!(suffix.chars().all(|c| c.is_ascii_hexdigit()), "{a}");
    }

    #[test]
    fn the_same_agent_and_secret_always_give_the_same_path() {
        assert_eq!(path_for("scout", "s"), path_for("scout", "s"));
    }

    #[test]
    fn two_agents_never_share_a_path() {
        let secret = "shared-secret";
        assert_ne!(path_for("scout", secret), path_for("archivist", secret));
    }

    #[test]
    fn an_agent_name_that_is_not_url_safe_still_gives_a_usable_path() {
        let path = path_for("Scout Research/2", "s");
        assert!(path.starts_with("/telegram/scout-research-2-"), "{path}");
        assert!(!path.contains(' '), "{path}");
        assert!(!path[10..].contains('/'), "{path}");
    }

    #[test]
    fn a_plain_http_url_is_refused_with_the_reason_telegram_will_not_give() {
        let err = public_url("http://bots.example.com", "/telegram/x").unwrap_err();
        assert!(err.contains("only to `https://`"), "{err}");
        assert!(err.contains("valid certificate"), "{err}");
    }

    #[test]
    fn a_port_telegram_does_not_deliver_to_is_refused() {
        let err = public_url("https://bots.example.com:9000", "/x").unwrap_err();
        assert!(err.contains("port 9000"), "{err}");
        assert!(err.contains("443"), "{err}");
        for port in TELEGRAM_PUBLIC_PORTS {
            assert!(
                public_url(&format!("https://bots.example.com:{port}"), "/x").is_ok(),
                "{port}"
            );
        }
    }

    #[test]
    fn a_url_with_no_port_is_the_normal_case_and_passes() {
        assert_eq!(
            public_url("https://bots.example.com/", "/telegram/scout-abc"),
            Ok("https://bots.example.com/telegram/scout-abc".to_string())
        );
    }

    #[test]
    fn an_ipv6_literal_authority_is_not_read_as_a_port() {
        assert!(public_url("https://[2001:db8::1]", "/x").is_ok());
        assert!(public_url("https://[2001:db8::1]:443", "/x").is_ok());
        let err = public_url("https://[2001:db8::1]:9000", "/x").unwrap_err();
        assert!(err.contains("port 9000"), "{err}");
    }

    #[test]
    fn an_unset_url_says_which_key_and_what_to_do() {
        let err = public_url("", "/x").unwrap_err();
        assert!(err.contains("webhook_url"), "{err}");
        assert!(err.contains("long_polling"), "{err}");
    }

    #[test]
    fn telegrams_published_ranges_are_the_default_and_they_match() {
        let allowed = cidrs(DEFAULT_ALLOWED_IPS);
        for ip in [
            "149.154.160.1",
            "149.154.175.254",
            "91.108.4.1",
            "91.108.7.9",
        ] {
            assert!(
                source_permitted(&allowed, ip.parse().unwrap()),
                "{ip} is a Telegram address"
            );
        }
        for ip in ["149.154.176.1", "91.108.8.1", "8.8.8.8"] {
            assert!(
                !source_permitted(&allowed, ip.parse().unwrap()),
                "{ip} is not a Telegram address"
            );
        }
    }

    #[test]
    fn loopback_is_in_the_default_list_because_the_default_bind_is_loopback() {
        let allowed = cidrs(DEFAULT_ALLOWED_IPS);
        assert!(source_permitted(&allowed, "127.0.0.1".parse().unwrap()));
        assert!(source_permitted(&allowed, "::1".parse().unwrap()));
    }

    #[test]
    fn an_ipv4_peer_on_a_dual_stack_listener_still_matches_an_ipv4_range() {
        let allowed = cidrs(&["149.154.160.0/20"]);
        let mapped: IpAddr = "::ffff:149.154.160.1".parse().unwrap();
        assert!(source_permitted(&allowed, mapped));
        let outside: IpAddr = "::ffff:8.8.8.8".parse().unwrap();
        assert!(!source_permitted(&allowed, outside));
    }

    #[test]
    fn an_empty_list_admits_nothing() {
        assert!(!source_permitted(&[], "8.8.8.8".parse().unwrap()));
    }

    #[test]
    fn a_bare_address_is_itself_and_nothing_else() {
        let allowed = cidrs(&["203.0.113.7"]);
        assert!(source_permitted(&allowed, "203.0.113.7".parse().unwrap()));
        assert!(!source_permitted(&allowed, "203.0.113.8".parse().unwrap()));
    }

    #[test]
    fn a_range_that_is_not_one_is_refused_by_name() {
        for bad in ["not-an-ip", "1.2.3.4/33", "1.2.3.4/x", "::1/129"] {
            let err = Cidr::parse(bad).unwrap_err();
            assert!(err.contains(bad), "{bad}: {err}");
        }
    }

    #[test]
    fn a_prefix_that_is_not_a_whole_number_of_bytes_still_masks_correctly() {
        let allowed = cidrs(&["149.154.160.0/20"]);
        assert!(source_permitted(&allowed, "149.154.160.0".parse().unwrap()));
        assert!(source_permitted(
            &allowed,
            "149.154.175.255".parse().unwrap()
        ));
        assert!(!source_permitted(
            &allowed,
            "149.154.159.255".parse().unwrap()
        ));
        assert!(!source_permitted(
            &allowed,
            "149.154.176.0".parse().unwrap()
        ));
    }

    #[test]
    fn a_valid_delivery_is_accepted() {
        let (r, _rx) = route("scout", "/telegram/scout-abc");
        let decision = decide(
            std::slice::from_ref(&r),
            &cidrs(DEFAULT_ALLOWED_IPS),
            "sekrit",
            "149.154.160.1".parse().unwrap(),
            &head("/telegram/scout-abc", Some("sekrit")),
            |_| true,
        );
        assert_eq!(
            decision,
            Decision::Accept {
                agent: "scout".into()
            }
        );
        assert!(decision.wants_body());
    }

    #[test]
    fn the_source_is_checked_before_anything_else() {
        let (r, _rx) = route("scout", "/telegram/scout-abc");
        assert_eq!(
            decide(
                std::slice::from_ref(&r),
                &cidrs(&["149.154.160.0/20"]),
                "sekrit",
                "8.8.8.8".parse().unwrap(),
                &head("/telegram/scout-abc", Some("sekrit")),
                |_| true,
            ),
            Decision::Forbidden
        );
    }

    #[test]
    fn an_unknown_path_is_a_404_and_never_reads_a_body() {
        let (r, _rx) = route("scout", "/telegram/scout-abc");
        let decision = decide(
            std::slice::from_ref(&r),
            &cidrs(&["8.8.8.8"]),
            "sekrit",
            "8.8.8.8".parse().unwrap(),
            &head("/telegram/guessed", Some("sekrit")),
            |_| true,
        );
        assert_eq!(decision, Decision::NotFound);
        assert!(!decision.wants_body());
    }

    #[test]
    fn a_missing_or_wrong_secret_is_a_401() {
        let (r, _rx) = route("scout", "/telegram/scout-abc");
        for presented in [None, Some("wrong"), Some("")] {
            let decision = decide(
                std::slice::from_ref(&r),
            &cidrs(&["8.8.8.8"]),
                "sekrit",
                "8.8.8.8".parse().unwrap(),
                &head("/telegram/scout-abc", presented),
                |_| true,
            );
            assert_eq!(decision, Decision::Unauthorized, "{presented:?}");
            assert!(!decision.wants_body(), "{presented:?}");
        }
    }

    #[test]
    fn an_oversized_delivery_is_refused_before_its_body_is_read() {
        let (r, _rx) = route("scout", "/telegram/scout-abc");
        let mut h = head("/telegram/scout-abc", Some("sekrit"));
        h.content_length = MAX_BODY_BYTES + 1;
        let decision = decide(
            std::slice::from_ref(&r),
            &cidrs(&["8.8.8.8"]),
            "sekrit",
            "8.8.8.8".parse().unwrap(),
            &h,
            |_| true,
        );
        assert_eq!(decision, Decision::TooLarge);
        assert!(!decision.wants_body());
    }

    #[test]
    fn a_paused_agent_does_not_receive() {
        let (r, _rx) = route("scout", "/telegram/scout-abc");
        assert_eq!(
            decide(
                std::slice::from_ref(&r),
            &cidrs(&["8.8.8.8"]),
                "sekrit",
                "8.8.8.8".parse().unwrap(),
                &head("/telegram/scout-abc", Some("sekrit")),
                |_| false,
            ),
            Decision::NotArmed
        );
    }

    #[test]
    fn anything_that_is_not_a_post_is_refused() {
        let (r, _rx) = route("scout", "/telegram/scout-abc");
        for method in ["GET", "PUT", "DELETE", "OPTIONS"] {
            let mut h = head("/telegram/scout-abc", Some("sekrit"));
            h.method = method.into();
            assert_eq!(
                decide(
                    std::slice::from_ref(&r),
            &cidrs(&["8.8.8.8"]),
                    "sekrit",
                    "8.8.8.8".parse().unwrap(),
                    &h,
                    |_| true
                ),
                Decision::BadMethod,
                "{method}"
            );
        }
    }

    #[test]
    fn a_query_string_does_not_break_the_route() {
        let (r, _rx) = route("scout", "/telegram/scout-abc");
        assert_eq!(
            decide(
                std::slice::from_ref(&r),
            &cidrs(&["8.8.8.8"]),
                "sekrit",
                "8.8.8.8".parse().unwrap(),
                &head("/telegram/scout-abc?x=1", Some("sekrit")),
                |_| true
            ),
            Decision::Accept {
                agent: "scout".into()
            }
        );
    }

    #[test]
    fn each_agent_reaches_only_its_own_route() {
        let (a, _ra) = route("scout", "/telegram/scout-aaa");
        let (b, _rb) = route("archivist", "/telegram/archivist-bbb");
        let routes = vec![a, b];
        assert_eq!(
            decide(
                &routes,
            &cidrs(&["8.8.8.8"]),
                "s",
                "8.8.8.8".parse().unwrap(),
                &head("/telegram/archivist-bbb", Some("s")),
                |_| true
            ),
            Decision::Accept {
                agent: "archivist".into()
            }
        );
    }

    #[test]
    fn a_sender_that_trickles_its_delivery_is_not_waited_on_past_the_delivery_budget() {
        let dir = crate::storage::scratch::root().join(format!("webhook-trickle-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = Arc::new(DaemonLog::open(&dir.join("daemon.log"), false).unwrap());
        let (route, _updates) = route("scout", "/hook/abc");
        let settings = Settings {
            bind: "127.0.0.1".into(),
            port: 0,
            url: String::new(),
            secret: "the-right-secret-value".into(),
            operator_set_secret: true,
            allowed_ips: cidrs(&["127.0.0.1/32"]),
            trusted_proxies: Vec::new(),
        };
        let receiver = serve(&settings, vec![route], Layout::at(&dir), log).unwrap();
        let mut wire = TcpStream::connect(receiver.local_addr).unwrap();
        wire.write_all(b"POST /hook/abc HTTP/1.1\r\n").unwrap();
        let mut trickling = wire.try_clone().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let trickler = std::thread::spawn(move || {
            while !stopping.load(Ordering::SeqCst) {
                if trickling.write_all(b"x").is_err() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(900));
            }
        });
        let started = std::time::Instant::now();
        wire.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
        let mut answer = [0u8; 256];
        let _ = wire.read(&mut answer);
        let held_for = started.elapsed();
        stop.store(true, Ordering::SeqCst);
        let _ = trickler.join();
        receiver.stop();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            held_for < A_DELIVERY_ARRIVES_WITHIN + std::time::Duration::from_secs(3),
            "a sender trickling a byte a second held the webhook's only thread for {held_for:?}"
        );
    }

    #[test]
    fn a_refused_delivery_that_carried_a_body_still_receives_its_status() {
        let dir = crate::storage::scratch::root().join(format!("webhook-reset-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let log = Arc::new(DaemonLog::open(&dir.join("daemon.log"), false).unwrap());
        let (route, _updates) = route("scout", "/hook/abc");
        let settings = Settings {
            bind: "127.0.0.1".into(),
            port: 0,
            url: String::new(),
            secret: "the-right-secret-value".into(),
            operator_set_secret: true,
            allowed_ips: cidrs(&["127.0.0.1/32"]),
            trusted_proxies: Vec::new(),
        };
        let receiver = serve(&settings, vec![route], layout, log).unwrap();
        let body = "x".repeat(4096);
        let mut wire = TcpStream::connect(receiver.local_addr).unwrap();
        wire.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        wire.write_all(
            format!(
                "POST /hook/abc HTTP/1.1\r\nHost: x\r\nX-Telegram-Bot-Api-Secret-Token: wrong\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let mut answer = Vec::new();
        let read = wire.read_to_end(&mut answer);
        receiver.stop();
        let _ = std::fs::remove_dir_all(&dir);
        let answer = String::from_utf8_lossy(&answer);
        assert!(
            read.is_ok() && answer.starts_with("HTTP/1.1 401"),
            "a refused delivery was closed with its body unread, so Telegram saw a reset instead of the status: {read:?} {answer:?}"
        );
    }

    fn post_update(receiver: &Receiver, body: &str) -> String {
        let mut wire = TcpStream::connect(receiver.local_addr).unwrap();
        wire.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        wire.write_all(
            format!(
                "POST /hook/abc HTTP/1.1\r\nHost: x\r\nX-Telegram-Bot-Api-Secret-Token: the-right-secret-value\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .unwrap();
        let mut answer = Vec::new();
        let _ = wire.read_to_end(&mut answer);
        String::from_utf8_lossy(&answer).to_string()
    }

    fn receiving(tag: &str, route: Route) -> (Receiver, std::path::PathBuf) {
        let dir = crate::storage::scratch::root().join(format!("webhook-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        crate::agents::index::install(&layout, &route.agent, crate::storage::perms::Policy::default()).unwrap();
        crate::agents::index::activate(&layout, &route.agent, crate::storage::perms::Policy::default()).unwrap();
        let log = Arc::new(DaemonLog::open(&dir.join("daemon.log"), false).unwrap());
        let settings = Settings {
            bind: "127.0.0.1".into(),
            port: 0,
            url: String::new(),
            secret: "the-right-secret-value".into(),
            operator_set_secret: true,
            allowed_ips: cidrs(&["127.0.0.1/32"]),
            trusted_proxies: Vec::new(),
        };
        (serve(&settings, vec![route], layout, log).unwrap(), dir)
    }

    const A_MESSAGE: &str = r#"{"update_id":41,"message":{"message_id":7,"date":0,"chat":{"id":5005,"type":"private"},"from":{"id":5005,"is_bot":false,"first_name":"Op"},"text":"is the build green?"}}"#;

    #[test]
    fn a_delivery_is_handed_to_its_agent_before_telegram_is_told_it_arrived() {
        let (route, updates) = route("scout", "/hook/abc");
        let (receiver, dir) = receiving("handed", route);
        let worker = std::thread::spawn(move || {
            let delivery = updates.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
            let text = delivery.update.text.clone();
            delivery.receipt.send(true).unwrap();
            text
        });
        let answer = post_update(&receiver, A_MESSAGE);
        let held = worker.join().unwrap();
        receiver.stop();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(answer.starts_with("HTTP/1.1 200"), "the control failed: a delivery for a receiving agent was not accepted: {answer:?}");
        assert!(held == "is the build green?", "Telegram was told the delivery arrived before it was handed to the agent");
    }

    #[test]
    fn a_delivery_its_agent_is_no_longer_receiving_is_refused_so_telegram_sends_it_again() {
        let (route, updates) = route("scout", "/hook/abc");
        drop(updates);
        let (receiver, dir) = receiving("gone", route);
        let answer = post_update(&receiver, A_MESSAGE);
        let unreadable = post_update(&receiver, "{not json");
        receiver.stop();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            answer.starts_with("HTTP/1.1 503"),
            "a delivery its agent is no longer receiving was answered as received, so Telegram will not send it again and it is lost: {answer:?}"
        );
        assert!(unreadable.starts_with("HTTP/1.1 200"), "the control failed: a body a retry cannot fix is asked for again: {unreadable:?}");
    }

    #[test]
    fn an_uninstall_hold_refuses_and_logs_the_webhook_delivery() {
        let (route, updates) = route("scout", "/hook/abc");
        let (receiver, dir) = receiving("uninstall-held", route);
        let layout = Layout::at(&dir);
        let hold = crate::agents::uninstall::uninstall_intent_path(&layout, "scout").unwrap();
        std::fs::write(hold, "unfinished removal").unwrap();
        let answer = post_update(&receiver, A_MESSAGE);
        let logged = std::fs::read_to_string(dir.join("daemon.log")).unwrap();
        assert!(answer.starts_with("HTTP/1.1 503"), "an uninstall hold accepted a delivery: {answer}");
        assert!(updates.try_recv().is_err(), "an uninstall hold reached the worker");
        assert!(logged.lines().any(|line| line.contains("/hook/abc") && line.contains("not receiving")), "the held delivery had no diagnostic: {logged}");
        receiver.stop();
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn answer_to(receiver: &Receiver, wire: &str) -> String {
        let mut stream = TcpStream::connect(receiver.local_addr).unwrap();
        stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        stream.write_all(wire.as_bytes()).unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        let mut answer = Vec::new();
        let _ = stream.read_to_end(&mut answer);
        String::from_utf8_lossy(&answer).to_string()
    }

    const WITH_THE_SECRET: &str = "POST /hook/abc HTTP/1.1\r\nHost: x\r\nX-Telegram-Bot-Api-Secret-Token: the-right-secret-value\r\n";

    #[test]
    fn a_delivery_whose_end_can_be_read_two_ways_is_refused_before_its_body() {
        let (route, updates) = route("scout", "/hook/abc");
        let (receiver, dir) = receiving("framing", route);
        let both = answer_to(
            &receiver,
            &format!("{WITH_THE_SECRET}Content-Length: 0\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n"),
        );
        let chunked = answer_to(
            &receiver,
            &format!("{WITH_THE_SECRET}Transfer-Encoding: chunked\r\n\r\n{:x}\r\n{A_MESSAGE}\r\n0\r\n\r\n", A_MESSAGE.len()),
        );
        let two_lengths = answer_to(
            &receiver,
            &format!("{WITH_THE_SECRET}Content-Length: {}\r\nContent-Length: 0\r\n\r\n{A_MESSAGE}", A_MESSAGE.len()),
        );
        receiver.stop();
        let delivered = updates.try_recv().is_ok();
        let log = std::fs::read_to_string(dir.join("daemon.log")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        for (case, answer) in [("both", &both), ("chunked", &chunked), ("two lengths", &two_lengths)] {
            assert!(
                answer.starts_with("HTTP/1.1 400"),
                "a delivery framed two ways ({case}) was answered as if its body had been read: {answer:?}"
            );
        }
        assert!(!delivered, "a delivery framed two ways was handed to its agent");
        assert!(
            log.contains(super::super::dashboard::CHUNKED_UNREAD) && log.contains(super::super::dashboard::TWO_LENGTHS),
            "the log does not say which framing was refused: {log:?}"
        );
    }

    #[test]
    fn a_delivery_whose_length_is_not_a_number_is_refused_rather_than_read_as_empty() {
        let (route, updates) = route("scout", "/hook/abc");
        let (receiver, dir) = receiving("length-word", route);
        let worker = std::thread::spawn(move || {
            let mut handed = Vec::new();
            while let Ok(delivery) = updates.recv_timeout(std::time::Duration::from_secs(1)) {
                handed.push(delivery.update.text.clone());
                let _ = delivery.receipt.send(true);
            }
            handed
        });
        let unnumbered = A_MESSAGE.replace("\"update_id\":41", "\"update_id\":42").replace("is the build green?", "sent with a worded length");
        let worded = answer_to(&receiver, &format!("{WITH_THE_SECRET}Content-Length: one hundred\r\n\r\n{unnumbered}"));
        let numbered = answer_to(&receiver, &format!("{WITH_THE_SECRET}Content-Length: {}\r\n\r\n{A_MESSAGE}", A_MESSAGE.len()));
        let handed = worker.join().unwrap();
        receiver.stop();
        let log = std::fs::read_to_string(dir.join("daemon.log")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(numbered.starts_with("HTTP/1.1 200"), "the control failed: a numbered length was refused: {numbered:?}");
        assert!(handed.contains(&"is the build green?".to_string()), "the control failed: the delivery with a numbered length was not handed to its agent: {handed:?}");
        assert!(!handed.contains(&"sent with a worded length".to_string()), "a delivery whose length is not a number was handed to its agent: {handed:?}");
        assert!(worded.starts_with("HTTP/1.1 400"), "a length that is not a number was read as an empty body: {worded:?}");
        assert!(log.contains(super::super::dashboard::LENGTH_NOT_A_NUMBER), "the log does not say the length was not a number: {log:?}");
    }

    #[test]
    fn a_delivery_cut_short_is_not_answered_as_received() {
        let (route, updates) = route("scout", "/hook/abc");
        let (receiver, dir) = receiving("short", route);
        let answer = answer_to(
            &receiver,
            &format!("{WITH_THE_SECRET}Content-Length: {}\r\n\r\n{}", A_MESSAGE.len(), &A_MESSAGE[..20]),
        );
        let whole = answer_to(
            &receiver,
            &format!("{WITH_THE_SECRET}Content-Length: 9\r\n\r\n{{not json"),
        );
        receiver.stop();
        let delivered = updates.try_recv().is_ok();
        let log = std::fs::read_to_string(dir.join("daemon.log")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(whole.starts_with("HTTP/1.1 200"), "the control failed: a whole body a retry cannot fix is asked for again: {whole:?}");
        assert!(
            answer.is_empty(),
            "a delivery whose sender stopped before its Content-Length was answered, so Telegram will not send it again: {answer:?}"
        );
        assert!(!delivered, "a delivery cut short was handed to its agent");
        assert!(
            log.contains(&format!("closed after 20 of its {} bytes", A_MESSAGE.len())),
            "the log does not say the delivery was cut short: {log:?}"
        );
    }

    #[test]
    fn every_refusal_answers_without_a_body() {
        for decision in [
            Decision::Forbidden,
            Decision::BadMethod,
            Decision::NotFound,
            Decision::Unauthorized,
            Decision::TooLarge,
            Decision::NotArmed,
            Decision::BadFraming,
        ] {
            assert!(!decision.wants_body(), "{decision:?}");
            assert_ne!(decision.status().0, 200, "{decision:?}");
        }
    }
}
