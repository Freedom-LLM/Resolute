use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use super::rpc::{self, Request, Response, code};
use super::server::{Category, ClientTrust, may_call};
use super::tokens::Store;
use crate::daemon::registry::Registry;
use crate::storage::Layout;

pub const DEFAULT_TRANSPORTS: &[&str] = &["unix"];

pub const MAX_UNAUTHENTICATED: usize = 32;

pub const DEFAULT_UNAUTHENTICATED_SECS: u64 = 120;

pub const DEFAULT_ELICITATION_TRUST: &[&str] = &["operator"];

#[derive(Clone, Debug)]
pub struct Settings {
    pub enabled: bool,
    pub network_enabled: bool,
    pub allow_plain: bool,
    pub certificate_file: std::path::PathBuf,
    pub identity_file: std::path::PathBuf,
    pub slots: usize,
    pub trusted_interfaces: Vec<String>,
    pub trusted_ranges: Vec<String>,
    pub transports: Vec<super::Transport>,
    pub unix_socket: std::path::PathBuf,
    pub sse_port: u16,
    pub websocket_port: u16,
    pub allowed_origins: Vec<String>,
    pub rate_limit_per_client: u32,
    pub rate_limit_global: u32,
    pub ring_buffer: usize,
    pub call_timeout_secs: u64,
    pub elicitation_trust: Vec<ClientTrust>,
    pub elicitation_timeout_secs: u64,
    pub exposed_roots: Vec<std::path::PathBuf>,
    pub unauthenticated_secs: u64,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            enabled: false,
            network_enabled: false,
            allow_plain: false,
            certificate_file: std::path::PathBuf::new(),
            identity_file: std::path::PathBuf::new(),
            slots: 32,
            trusted_interfaces: Vec::new(),
            trusted_ranges: Vec::new(),
            transports: DEFAULT_TRANSPORTS
                .iter()
                .filter_map(|raw| super::Transport::parse(raw))
                .collect(),
            unix_socket: std::path::PathBuf::new(),
            sse_port: 17777,
            websocket_port: 17778,
            allowed_origins: Vec::new(),
            rate_limit_per_client: super::server::DEFAULT_RATE_LIMIT_PER_SEC,
            rate_limit_global: 50,
            ring_buffer: 1000,
            call_timeout_secs: 0,
            elicitation_trust: DEFAULT_ELICITATION_TRUST
                .iter()
                .filter_map(|raw| ClientTrust::parse(raw))
                .collect(),
            elicitation_timeout_secs: super::elicitation::DEFAULT_TIMEOUT_SECS,
            exposed_roots: Vec::new(),
            unauthenticated_secs: DEFAULT_UNAUTHENTICATED_SECS,
        }
    }
}

impl Settings {
    pub fn from_config(cfg: &crate::config::Config, layout: &Layout) -> Settings {
        let str_at = |path: &str| {
            cfg.get(path)
                .and_then(|e| e.node.as_str())
                .map(str::to_owned)
                .filter(|s| !s.is_empty())
        };
        let int_at = |path: &str| cfg.get(path).and_then(|e| e.node.as_integer());
        let array_at = |path: &str| {
            cfg.get(path).and_then(|e| e.node.as_array()).map(|nodes| {
                nodes
                    .iter()
                    .filter_map(|n| n.as_str().map(str::to_owned))
                    .collect::<Vec<String>>()
            })
        };

        let mut settings = Settings {
            unix_socket: layout.root().join("mcp.sock"),
            ..Settings::default()
        };
        if let Some(enabled) = cfg.get("mcp_server.enabled").and_then(|e| e.node.as_bool()) {
            settings.enabled = enabled;
        }
        settings.certificate_file = str_at("mcp_server.certificate_file").map(std::path::PathBuf::from).unwrap_or_default();
        settings.identity_file = str_at("mcp_server.identity_file").map(std::path::PathBuf::from).unwrap_or_default();
        settings.allow_plain = cfg.get("mcp_server.allow_plain").and_then(|entry| entry.node.as_bool()).unwrap_or(false)
            && super::admission::Admission::load(layout.root()).plain_consent();
        if let Some(path) = str_at("mcp_server.unix_socket") {
            settings.unix_socket = std::path::PathBuf::from(path);
        }
        if let Some(list) = array_at("mcp_server.transports") {
            let parsed: Vec<_> = list
                .iter()
                .filter_map(|raw| super::Transport::parse(raw))
                .collect();
            if !parsed.is_empty() {
                settings.transports = parsed;
            }
        }
        if let Some(origins) = array_at("mcp_server.allowed_origins") {
            settings.allowed_origins = origins;
        }
        if let Some(port) = int_at("mcp_server.sse_port") {
            settings.sse_port = port.clamp(1, 65535) as u16;
        }
        if let Some(port) = int_at("mcp_server.websocket_port") {
            settings.websocket_port = port.clamp(1, 65535) as u16;
        }
        if let Some(limit) = int_at("mcp_server.rate_limit_per_client") {
            settings.rate_limit_per_client = limit.clamp(1, 100_000) as u32;
        }
        if let Some(limit) = int_at("mcp_server.rate_limit_global") {
            settings.rate_limit_global = limit.clamp(1, 1_000_000) as u32;
        }
        if let Some(size) = int_at("mcp_server.ring_buffer") {
            settings.ring_buffer = size.clamp(1, 1_000_000) as usize;
        }
        if let Some(secs) = cfg.written_in_a_layer("mcp_server.call_timeout_secs").and_then(|entry| entry.node.as_integer()) {
            settings.call_timeout_secs = secs.clamp(1, 86_400) as u64;
        }
        if let Some(list) = array_at("mcp_server.elicitation_trust_levels") {
            let parsed: Vec<_> = list
                .iter()
                .filter_map(|raw| ClientTrust::parse(raw))
                .collect();
            if list.is_empty() || !parsed.is_empty() {
                settings.elicitation_trust = parsed;
            }
        }
        if let Some(list) = array_at("mcp_server.exposed_roots") {
            settings.exposed_roots = list.iter().map(std::path::PathBuf::from).collect();
        }
        if let Some(secs) = int_at("mcp_server.elicitation_timeout_secs") {
            settings.elicitation_timeout_secs = secs.clamp(1, 86_400) as u64;
        }
        settings.network_enabled = cfg.get("mcp_server.network_enabled").and_then(|entry| entry.node.as_bool()).unwrap_or(false);
        settings.slots = int_at("mcp_server.slots").filter(|value| [32, 40, 48, 56, 64].contains(value)).unwrap_or(32) as usize;
        settings.trusted_interfaces = array_at("mcp_server.trusted_interfaces").unwrap_or_default();
        settings.trusted_ranges = array_at("mcp_server.trusted_ranges").unwrap_or_default();
        settings
    }

    pub fn serves(&self, transport: super::Transport) -> bool {
        transport == super::Transport::Stdio || self.transports.contains(&transport)
    }
}

#[derive(Debug)]
struct Bucket {
    limit: u32,
    used: u32,
    window: Instant,
    durable: Option<std::path::PathBuf>,
    unavailable: Option<String>,
}

impl Bucket {
    fn global(limit: u32, home: &std::path::Path) -> Bucket {
        let mut held = Self::new(limit);
        held.durable = Some(home.join("mcp-server-rate.json"));
        held
    }
    #[cfg(test)]
    fn allow_global_at(&mut self, at: u64) -> bool { self.allow_global(|| Ok(at)) }
    fn allow_global(&mut self, clock: impl FnOnce() -> Result<u64,String>) -> bool {
        let Some(path) = self.durable.as_ref() else { return self.allow(); };
        let counted = (|| -> Result<bool, String> {
            if let Some(parent) = path.parent() { std::fs::create_dir_all(parent).map_err(|why| why.to_string())?; }
            let guard = crate::storage::lock::exclusive(path);
            if !guard.was_taken() { return Err("the global RPC rate record cannot be locked".into()); }
            let at=clock()?;
            use std::os::unix::fs::OpenOptionsExt;
            use std::io::Read;
            let bytes = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).and_then(|mut file| {
                if !file.metadata()?.is_file() { return Err(std::io::Error::other("the global RPC rate record is not a regular file")); }
                let mut bytes=Vec::new(); file.read_to_end(&mut bytes)?; Ok(bytes)
            });
            let mut record: Value = match bytes {
                Ok(bytes) => serde_json::from_slice(&bytes).map_err(|why| format!("the global RPC rate record cannot be read: {why}"))?,
                Err(why) if why.kind() == std::io::ErrorKind::NotFound => json!({"at":at,"used":0}),
                Err(why) => return Err(why.to_string()),
            };
            let stamp=record["at"].as_u64().ok_or("the global RPC rate record has no clock")?;
            let mut used=record["used"].as_u64().ok_or("the global RPC rate record has no count")?;
            let stamp=if at < stamp { at } else if at.saturating_sub(stamp) >= 1_000 { used=0; at } else { stamp };
            let allowed=used < u64::from(self.limit);
            if allowed { used += 1; }
            record=json!({"at":stamp,"used":used});
            crate::storage::atomic::write_replace(path,record.to_string().as_bytes(),crate::storage::perms::Policy::new(0o600),crate::storage::perms::Class::Data).map_err(|why| format!("the global RPC rate count could not be written: {why}"))?;
            Ok(allowed)
        })();
        match counted { Ok(allowed) => { self.unavailable=None; allowed }, Err(why) => { self.unavailable=Some(why); false } }
    }

    fn new(limit: u32) -> Bucket {
        Bucket {
            limit,
            used: 0,
            window: Instant::now(),
            durable: None,
            unavailable: None,
        }
    }

    fn allow(&mut self) -> bool {
        if self.window.elapsed() >= Duration::from_secs(1) {
            self.window = Instant::now();
            self.used = 0;
        }
        if self.used >= self.limit { self.unavailable=None; return false; }
        if self.durable.is_some()
            && !self.allow_global(|| {
                let mut at=libc::timespec { tv_sec:0, tv_nsec:0 };
                // SAFETY: at is a valid writable timespec for this call.
                if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME,&mut at) } != 0 {
                    return Err(format!("the monotonic boot clock cannot count RPC requests: {}",std::io::Error::last_os_error()));
                }
                Ok((at.tv_sec.max(0) as u64).saturating_mul(1000).saturating_add(at.tv_nsec.max(0) as u64 / 1_000_000))
            }) { return false; }
        self.used += 1;
        true
    }

}

pub struct Outbound {
    queue: Mutex<VecDeque<(String, Option<u64>)>>,
    capacity: usize,
    gap: Mutex<bool>,
    last_seq: AtomicU64,
    popped_seq: Mutex<Option<u64>>,
    signal: Condvar,
    closed: AtomicBool,
}

impl Outbound {
    #[cfg(test)]
    pub fn new_for_test(capacity: usize) -> Outbound {
        Outbound::new(capacity)
    }

    fn new(capacity: usize) -> Outbound {
        Outbound {
            queue: Mutex::new(VecDeque::new()),
            capacity: capacity.max(1),
            gap: Mutex::new(false),
            last_seq: AtomicU64::new(0),
            popped_seq: Mutex::new(None),
            signal: Condvar::new(),
            closed: AtomicBool::new(false),
        }
    }

    pub fn push(&self, line: String, seq: Option<u64>) {
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        if queue.len() >= self.capacity {
            queue.pop_front();
            *self.gap.lock().unwrap_or_else(|e| e.into_inner()) = true;
        }
        queue.push_back((line, seq));
        self.signal.notify_all();
    }

    pub fn pop(&self, timeout: Duration) -> Option<String> {
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        if queue.is_empty() && !self.closed.load(Ordering::SeqCst) {
            let (next, _) = self.signal.wait_timeout(queue, timeout)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            queue = next;
        }
        if std::mem::take(&mut *self.gap.lock().unwrap_or_else(|e| e.into_inner())) {
            let seq=self.last_seq.load(Ordering::SeqCst);
            return Some(Response::notification(
                super::server::STREAM_GAP_NOTIFICATION,
                json!({"last_delivered_seq":seq,"message":super::server::stream_gap(seq)}),
            ).line());
        }
        let (line, seq) = queue.pop_front()?;
        *self.popped_seq.lock().unwrap_or_else(|e| e.into_inner()) = seq;
        Some(line)
    }

    pub fn acknowledge_written(&self) {
        if let Some(seq) = self.popped_seq.lock().unwrap_or_else(|e| e.into_inner()).take() {
            self.last_seq.store(seq, Ordering::SeqCst);
        }
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.signal.notify_all();
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    pub fn depth(&self) -> usize {
        self.queue.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

pub struct ClientHandle {
    pub id: u64,
    pub transport: super::Transport,
    trust: Mutex<Option<ClientTrust>>,
    tools: Mutex<Vec<String>>,
    projects: Mutex<Vec<String>>,
    token_id: Mutex<Option<String>>,
    source: Mutex<Option<super::admission::Source>>,
    peer_address: Mutex<Option<std::net::IpAddr>>,
    reservation_hint: Mutex<Option<String>>,
    pending_token: Mutex<Option<String>>,
    device_challenge: Mutex<Option<super::admission::DeviceChallenge>>,
    channel_binding: Mutex<Option<String>>,
    encrypted: AtomicBool,
    transport_ready: AtomicBool,
    device_proved: AtomicBool,
    timed_out: AtomicBool,
    name: Mutex<String>,
    connected: Instant,
    rate: Mutex<Bucket>,
    subscribed: Mutex<Vec<String>>,
    pub outbound: Arc<Outbound>,
}

const AWAY_AND_SUSPENDED: &str = "Resolute is locked down, and a client that reaches it over the network is away from the machine, so it is suspended and nothing was done. The owner lifts the lockdown on the machine with `resolute devices lift`.";

fn network_transport(transport: super::Transport) -> bool {
    matches!(transport, super::Transport::SseHttp | super::Transport::WebSocket)
}

fn pending_network_place(client: &ClientHandle, admission: &super::admission::Admission) -> bool {
    network_transport(client.transport) && client.trust().is_none() && !client.outbound.is_closed()
        && !client.reservation_hint.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|token| admission.has_reservation(token))
}

fn pending_network_places(clients: &[Arc<ClientHandle>], admission: &super::admission::Admission) -> usize {
    clients.iter().filter(|client| pending_network_place(client, admission)).count()
}

impl ClientHandle {
    pub(crate) fn set_peer_address(&self, address: std::net::IpAddr) {
        *self.peer_address.lock().unwrap_or_else(|why| why.into_inner()) = Some(address);
    }

    pub(crate) fn set_encrypted(&self, encrypted: bool) { self.encrypted.store(encrypted, Ordering::SeqCst); self.transport_ready.store(true, Ordering::SeqCst); }

    pub(crate) fn set_channel_binding(&self, binding: Option<String>) {
        *self.channel_binding.lock().unwrap_or_else(|why| why.into_inner()) = binding;
    }

    pub(crate) fn accepts_request(&self, source: &super::admission::Source, encrypted: bool) -> bool {
        self.source.lock().unwrap_or_else(|e| e.into_inner()).as_ref() == Some(source)
            && self.encrypted.load(Ordering::SeqCst) == encrypted
    }

    pub fn trust(&self) -> Option<ClientTrust> {
        *self.trust.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn name(&self) -> String {
        if self.token_id.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
            return String::new();
        }
        let held = self.tools.lock().unwrap_or_else(|e| e.into_inner());
        let mut sources = held.iter().filter_map(|capability| capability.strip_prefix("relay-source:"))
            .filter(|source| !source.is_empty() && !source.contains("__"));
        match (sources.next(), sources.next()) {
            (Some(source), None) => source.to_string(),
            _ => String::new(),
        }
    }

    pub fn label(&self) -> String {
        let name = self.name.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let source = self.name();
        let identity = if source.is_empty() {
            format!("mcp-client-{}", self.id)
        } else {
            format!("{source} (mcp-client-{})", self.id)
        };
        if name.is_empty() {
            identity
        } else {
            format!("{identity}; claimed name: {name}")
        }
    }

    pub fn row(&self) -> Value {
        json!({
            "client_id": self.id,
            "name": self.name.lock().unwrap_or_else(|e| e.into_inner()).clone(),
            "transport": self.transport.as_str(),
            "trust": self.trust().map(|t| t.as_str()),
            "relay_source": self.name(),
            "token_id": self.token_id.lock().unwrap_or_else(|e| e.into_inner()).clone(),
            "source_address": self.source.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(super::admission::Source::source_id),
            "plain": network_transport(self.transport) && self.transport_ready.load(Ordering::SeqCst) && !self.encrypted.load(Ordering::SeqCst),
            "encrypted": network_transport(self.transport) && self.encrypted.load(Ordering::SeqCst),
            "transport_pending": network_transport(self.transport) && !self.transport_ready.load(Ordering::SeqCst),
            "security_layer": if self.device_proved.load(Ordering::SeqCst) { 2 } else { 1 },
            "connected_sec": self.connected.elapsed().as_secs(),
            "subscriptions": self.subscribed.lock().unwrap_or_else(|e| e.into_inner()).clone(),
            "queue_depth": self.outbound.depth(),
        })
    }
}

enum Authentication {
    Ready,
    Challenge(Value),
    Refused(i64, String, bool),
}

struct SubscriptionSink {
    client: Arc<ClientHandle>,
    layout: Layout,
}

impl crate::daemon::registry::Sink for SubscriptionSink {
    fn device(&self) -> Option<String> {
        None
    }

    fn asks_a_person(&self) -> bool {
        false
    }

    fn send(&self, message: &crate::daemon::protocol::ServerMessage) {
        let crate::daemon::protocol::ServerMessage::Event { session_id, event } = message else {
            return;
        };
        let Some(trust) = self.client.trust() else {
            return;
        };
        if network_transport(self.client.transport) && crate::daemon::devices::locked_down_unless_unchanged(self.layout.root()) {
            if !self.client.outbound.is_closed() {
                self.client.outbound.push(Response::notification("server.disconnect", json!({"reason": AWAY_AND_SUSPENDED})).line(), None);
                self.client.outbound.close();
            }
            return;
        }
        if !session_is_granted(&self.layout, &self.client, trust, session_id) {
            return;
        }
        let tools = self
            .client
            .tools
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(filtered) = filter_event(trust, &tools, event) else {
            return;
        };
        let seq = event.get("seq").and_then(Value::as_u64);
        self.client.outbound.push(
            Response::notification(
                "events.event",
                json!({ "session_id": session_id, "event": filtered }),
            )
            .line(),
            seq,
        );
    }
}

pub const KEPT_FROM_A_CLIENT_THAT_CANNOT_DECIDE: [&str; 2] = ["pending_facts", "question"];

pub fn status_as_seen_by(trust: ClientTrust, mut row: Value) -> Value {
    if trust != ClientTrust::Operator
        && let Some(fields) = row.as_object_mut()
    {
        for field in KEPT_FROM_A_CLIENT_THAT_CANNOT_DECIDE {
            fields.remove(field);
        }
    }
    row
}

pub fn filter_event(trust: ClientTrust, tools: &[String], event: &Value) -> Option<Value> {
    let event_type = event.get("type").and_then(Value::as_str).unwrap_or("");
    match trust {
        ClientTrust::Operator => Some(event.clone()),
        ClientTrust::Monitor => Some(json!({
            "seq": event.get("seq").cloned().unwrap_or(Value::Null),
            "ts": event.get("ts").cloned().unwrap_or(Value::Null),
            "type": event_type,
        })),
        ClientTrust::Limited => {
            if event_type == "model_turn" {
                return None;
            }
            let tool = event
                .get("payload")
                .and_then(|p| p.get("tool"))
                .and_then(Value::as_str);
            match tool {
                Some(tool) if tools.iter().any(|t| t == tool) => Some(event.clone()),
                _ => None,
            }
        }
    }
}

fn project_directory(r: &Request) -> Result<String, Response> {
    let path = {
        let path = r.required_str("project_path")?;
        path.to_string()
    };
    match crate::storage::presence::at(std::path::Path::new(&path)) {
        crate::storage::presence::Presence::Directory => match std::fs::canonicalize(&path) {
            Ok(leads_to) => leads_to.into_os_string().into_string().map_err(|_| r.fail(
                code::INVALID_PARAMS,
                &format!("The canonical project directory for `{path}` is not UTF-8, so it cannot identify a project without changing its name. Choose a project whose canonical path is UTF-8, then retry. Nothing was read or changed. Manual: MCP."),
            )),
            Err(err) => Err(r.fail(
                code::INTERNAL_ERROR,
                &format!("`{path}` is a directory, and where it leads could not be resolved: {err}. Nothing sent with this call was acted on."),
            )),
        },
        crate::storage::presence::Presence::File => Err(r.fail(
            code::INVALID_PARAMS,
            &format!("`{path}` is a file. `project_path` is the directory to work in."),
        )),
        crate::storage::presence::Presence::Absent => Err(r.fail(
            code::INVALID_PARAMS,
            &format!("There is no directory at `{path}`."),
        )),
        crate::storage::presence::Presence::Unexaminable(err) => Err(r.fail(
            code::INTERNAL_ERROR,
            &format!(
                "`{path}` could not be examined: {err}. Nothing sent with this call \
                 will change that."
            ),
        )),
    }
}

fn prompt_json(prompt: &crate::storage::prompts::Prompt) -> Value {
    serde_json::json!({
        "id": prompt.id.to_string(),
        "name": prompt.name,
        "category": prompt.category,
        "body": prompt.body,
        "created_at": prompt.created_at,
        "updated_at": prompt.updated_at,
    })
}

pub struct Provider {
    registry: Registry,
    layout: Layout,
    settings: Settings,
    tokens: Mutex<Store>,
    clients: Mutex<Vec<Arc<ClientHandle>>>,
    global_rate: Mutex<Bucket>,
    elicitations: Mutex<HashMap<u64, Pending>>,
    answered: Condvar,
    next_request_id: AtomicU64,
    started: Instant,
    waiting_calls: std::sync::atomic::AtomicUsize,
    admission: Mutex<super::admission::Admission>,
    handshakes: Mutex<Vec<HandshakeClaim>>,
    next_handshake_id: AtomicU64,
    network_refusals: Mutex<(HashMap<String, Instant>, Option<Instant>)>,
}

struct HandshakeClaim {
    id: u64,
    source: String,
    transport: super::Transport,
    stream: std::net::TcpStream,
}

impl HandshakeClaim {
    fn peer_gone(&self) -> bool {
        use std::os::fd::AsRawFd;
        let mut byte = 0u8;
        // SAFETY: stream holds a live socket and byte is a writable one-byte receive buffer; peeking does not consume input.
        let read = unsafe { libc::recv(self.stream.as_raw_fd(), std::ptr::from_mut(&mut byte).cast(), 1, libc::MSG_PEEK | libc::MSG_DONTWAIT) };
        read == 0 || read < 0 && matches!(std::io::Error::last_os_error().kind(), std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::NotConnected | std::io::ErrorKind::BrokenPipe)
    }
}

pub(crate) struct Handshake { provider: Arc<Provider>, id: u64 }

impl Drop for Handshake {
    fn drop(&mut self) { self.provider.handshakes.lock().unwrap_or_else(|e| e.into_inner()).retain(|claim| claim.id != self.id); }
}

struct Pending {
    client_id: u64,
    answer: Option<Value>,
}

fn call_failed(payload: &Value) -> bool {
    if let Some(said) = payload.get("success") {
        return said == &Value::Bool(false);
    }
    payload.get("error").is_some()
}

impl Provider {
    pub fn new(registry: Registry, layout: Layout, mut settings: Settings) -> Provider {
        settings.allow_plain &= super::admission::Admission::load(layout.root()).plain_consent();
        let tokens = Store::load(super::tokens::store_path(&layout));
        let global_rate = Mutex::new(Bucket::global(settings.rate_limit_global, layout.root()));
        let mut admission = super::admission::Admission::load(layout.root());
        if tokens.why_unreadable().is_none() && let Err(why) = admission.retain_tokens(&tokens.ids()) {
            crate::daemon::log::note(&layout, &format!("MCP reservation recovery could not finish: {why}"));
        }
        let admission = Mutex::new(admission);
        Provider {
            admission,
            handshakes: Mutex::new(Vec::new()),
            next_handshake_id: AtomicU64::new(1),
            network_refusals: Mutex::new((HashMap::new(), None)),
            registry,
            layout,
            settings,
            tokens: Mutex::new(tokens),
            clients: Mutex::new(Vec::new()),
            global_rate,
            elicitations: Mutex::new(HashMap::new()),
            answered: Condvar::new(),
            next_request_id: AtomicU64::new(1),
            started: Instant::now(),
            waiting_calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    pub fn handle_waiting(self: &Arc<Self>, client: &Arc<ClientHandle>, request: rpc::Request) -> Option<Response> {
        if !WAITS_OFF_THE_READER.contains(&request.method.as_str()) { return self.handle(client, &request); }
        if self.waiting_calls.try_update(Ordering::SeqCst, Ordering::SeqCst, |held| (held < 64).then_some(held + 1)).is_err() {
            return Some(request.fail(code::RATE_LIMITED, "There are 64 external calls waiting. Retry after one answers or a client disconnects. The manual explains this under \"When a remote client cannot connect\"."));
        }
        let provider = Arc::clone(self);
        let client = Arc::clone(client);
        let failed = request.clone();
        let spawned = std::thread::Builder::new().name("mcp-call".into()).spawn(move || {
            struct Waiting<'a>(&'a std::sync::atomic::AtomicUsize);
            impl Drop for Waiting<'_> { fn drop(&mut self) { self.0.fetch_sub(1, Ordering::SeqCst); } }
            let _waiting = Waiting(&provider.waiting_calls);
            if let Some(response) = provider.handle(&client, &request)
                && !provider.cut_off_if_away_and_locked_down(&client) {
                    client.outbound.push(response.line(), None);
                }
        });
        if let Err(error) = spawned {
            self.waiting_calls.fetch_sub(1, Ordering::SeqCst);
            return Some(failed.fail(code::INTERNAL_ERROR, &format!("The call's waiting thread could not start: {error}")));
        }
        None
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn admit_client(&self, transport: super::Transport) -> Option<Arc<ClientHandle>> {
        let admission = self.admission.lock().unwrap_or_else(|e| e.into_inner());
        let mut clients = self.clients.lock().unwrap_or_else(|e| e.into_inner());
        let strangers = if network_transport(transport) {
            if admission.capacity(self.settings.slots).is_err() { return None; }
            admission.reservation_count().saturating_add(pending_network_places(&clients, &admission))
        } else {
            clients.iter().filter(|client| client.transport == transport && client.trust().is_none() && !client.outbound.is_closed()).count()
        };
        if transport.requires_auth() && strangers >= self.settings.slots { return None; }
        let client = self.new_client(transport);
        clients.push(Arc::clone(&client));
        Some(client)
    }

    pub fn admit_source(&self, transport: super::Transport, source: super::admission::Source) -> Result<Arc<ClientHandle>, String> {
        self.admit_source_since(transport, source, Instant::now())
    }

    pub(crate) fn admit_source_since(&self, transport: super::Transport, source: super::admission::Source, since: Instant) -> Result<Arc<ClientHandle>, String> {
        let mut admission = self.admission.lock().unwrap_or_else(|e| e.into_inner());
        let mut clients = self.clients.lock().unwrap_or_else(|e| e.into_inner());
        admission.permits(&source, super::admission::now())?;
        if clients.iter().any(|client| client.trust().is_none() && !client.outbound.is_closed() && client.source.lock().unwrap_or_else(|e| e.into_inner()).as_ref() == Some(&source)) {
            return Err(format!("This source already has a pending MCP connection. A gateway can hide several devices behind one address. {}", super::admission::MANUAL));
        }
        let hint = if network_transport(transport) {
            admission.capacity(self.settings.slots)?;
            let occupied = clients.iter().filter(|client| !client.outbound.is_closed()).filter_map(|client| {
                client.token_id.lock().unwrap_or_else(|e| e.into_inner()).clone().or_else(|| client.reservation_hint.lock().unwrap_or_else(|e| e.into_inner()).clone())
            }).collect();
            let hint = admission.hint_for(&source, &occupied);
            if hint.is_none() && admission.reservation_count().saturating_add(pending_network_places(&clients, &admission)) >= self.settings.slots {
                return Err(format!("The MCP network places are all reserved or pending. {}", super::admission::MANUAL));
            }
            hint
        } else {
            if clients.iter().filter(|client| client.transport == transport && client.trust().is_none() && !client.outbound.is_closed()).count() >= self.settings.slots {
                return Err(format!("The local socket's pending MCP places are full. {}", super::admission::MANUAL));
            }
            None
        };
        let client = self.new_client_since(transport, since);
        *client.source.lock().unwrap_or_else(|e| e.into_inner()) = Some(source);
        *client.reservation_hint.lock().unwrap_or_else(|e| e.into_inner()) = hint;
        clients.push(Arc::clone(&client));
        Ok(client)
    }

    pub(crate) fn capped_prefix_of(&self, source: &super::admission::Source) -> Option<String> {
        let prefix = source.prefix_id()?;
        let admission = self.admission.lock().unwrap_or_else(|e| e.into_inner());
        (!admission.a_reserved_client_was_last_at(source)).then_some(prefix)
    }

    pub(crate) fn network_capacity(&self) -> Result<(), String> {
        self.admission.lock().unwrap_or_else(|e| e.into_inner()).capacity(self.settings.slots)
    }

    pub(crate) fn begin_handshake(self: &Arc<Self>, source: &super::admission::Source, transport: super::Transport, stream: &std::net::TcpStream) -> Result<Handshake, String> {
        self.source_permitted(source)?;
        let mut handshakes = self.handshakes.lock().unwrap_or_else(|e| e.into_inner());
        if self.clients.lock().unwrap_or_else(|error| error.into_inner()).iter().any(|client| {
            (transport == super::Transport::WebSocket || client.transport == super::Transport::WebSocket) && client.trust().is_none() && !client.outbound.is_closed() && client.source.lock().unwrap_or_else(|error| error.into_inner()).as_ref() == Some(source)
        }) {
            return Err(format!("This source already has a pending MCP connection. A gateway can hide several devices behind one address. {}", super::admission::MANUAL));
        }
        let stream = stream.try_clone().map_err(|why| format!("The MCP handshake socket cannot be retained: {why}. {}", super::admission::MANUAL))?;
        handshakes.retain(|claim| !claim.peer_gone());
        let source = source.source_id();
        if handshakes.iter().any(|claim| claim.source == source) || handshakes.iter().filter(|claim| claim.transport == transport).count() >= self.settings.slots {
            return Err(format!("This source already has a pending handshake or this transport's pending places are full. {}", super::admission::MANUAL));
        }
        let id = self.next_handshake_id.fetch_add(1, Ordering::SeqCst);
        handshakes.push(HandshakeClaim { id, source, transport, stream });
        Ok(Handshake { provider:Arc::clone(self), id })
    }

    pub(crate) fn source_failure(&self, source: &super::admission::Source) -> Result<(), String> {
        let (result, refused) = {
            let mut admission = self.admission.lock().unwrap_or_else(|e| e.into_inner());
            let result = admission.strike(source, super::admission::now());
            let refused = result.is_err() || admission.permits_existing(source, super::admission::now()).is_err();
            (result, refused)
        };
        if refused {
            let clients = self.clients.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let mut admission = self.admission.lock().unwrap_or_else(|error| error.into_inner());
            for client in &clients {
                if client.trust().is_some() { continue; }
                if client.source.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|held| {
                    admission.permits_existing(held, super::admission::now()).is_err()
                }) { client.outbound.close(); }
            }
        }
        result
    }

    pub(crate) fn note_tcp_account_fallback(&self) {
        crate::daemon::log::note(&self.layout, "The loopback TCP account could not be read from the kernel connection table; source limits fall back to its address. Manual: MCP network access and client places.");
    }

    pub(crate) fn note_network_refusal(&self, source: &str, why: &str) {
        let (log, overflow) = {
            let mut held = self.network_refusals.lock().unwrap_or_else(|error| error.into_inner());
            held.0.retain(|_, at| at.elapsed() < Duration::from_secs(60));
            if held.1.is_some_and(|at| at.elapsed() >= Duration::from_secs(60)) { held.1 = None; }
            if held.0.contains_key(source) { (false, false) }
            else if held.0.len() >= 1024 {
                let first = held.1.is_none();
                if first { held.1 = Some(Instant::now()); }
                (false, first)
            } else {
                held.0.insert(source.to_string(), Instant::now());
                (true, false)
            }
        };
        if log { crate::daemon::log::note(&self.layout, &format!("MCP connection refused for {source}: {why}")); }
        if overflow { crate::daemon::log::note(&self.layout, "Further capacity refusals are no longer counted for this minute because the source log limit was reached. Close unused connections and inspect the MCP network list. Manual: MCP network access and client places."); }
    }

    pub(crate) fn source_permitted(&self, source: &super::admission::Source) -> Result<(), String> {
        self.admission.lock().unwrap_or_else(|e| e.into_inner()).permits(source, super::admission::now())
    }

    pub(crate) fn authentication_failed(&self, client: &ClientHandle) {
        let source = client.source.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(source) = source { let _ = self.source_failure(&source); }
    }

    pub fn admission_control(&self, action: &str, value: &str) -> Result<Value, String> {
        use super::admission::MANUAL;
        let mut tokens = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        let clients = self.clients.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut admission = self.admission.lock().unwrap_or_else(|e| e.into_inner());
        let close = |id: &str, network_only: bool| {
            for client in clients.iter().filter(|client| !network_only || network_transport(client.transport)) {
                if client.token_id.lock().unwrap_or_else(|e| e.into_inner()).as_deref() == Some(id)
                    || client.pending_token.lock().unwrap_or_else(|e| e.into_inner()).as_deref() == Some(id)
                    || client.reservation_hint.lock().unwrap_or_else(|e| e.into_inner()).as_deref() == Some(id) { client.outbound.close(); }
            }
        };
        match action {
            "list" | "connections" => {},
            "disconnect" => {
                if !tokens.tokens().iter().any(|token| token.id == value) { return Err(format!("This MCP token is not issued. List the devices and choose an issued token ID. {MANUAL}")); }
                close(value, false);
            }
            "release" => { admission.release(value)?; close(value, true); }
            "revoke" => {
                tokens.revoke(value, crate::storage::perms::Policy::default()).map_err(|why| format!("{why}. {MANUAL}"))?;
                close(value, false);
                admission.forget(value)?;
            }
            "approve" | "pair_key" => {
                let (id, raw) = value.split_once(' ').ok_or_else(|| format!("This MCP owner action needs the token ID followed by an exact address or public key. {MANUAL}"))?;
                if action == "approve" {
                    let address = raw.trim().parse().map_err(|_| format!("An MCP address approval needs an exact numeric source address. {MANUAL}"))?;
                    if !super::network::private(address) { return Err(format!("Public internet source addresses are always refused for MCP. {MANUAL}")); }
                    tokens.approve_address(id, address)?;
                    close(id, false);
                    admission.approve_origin(id, address)?;
                } else {
                    tokens.pair_key(id, Some(raw.trim()))?;
                    close(id, false);
                }
            }
            "unpair_key" => { tokens.pair_key(value, None)?; close(value, false); }
            "unblock" => admission.unblock(value)?,
            _ => return Err(format!("Unknown MCP admission action. {MANUAL}")),
        }
        let pending = pending_network_places(&clients, &admission);
        let mut status = admission.status(self.settings.slots);
        status["pending_network"] = json!(pending);
        status["pending_local"] = json!(clients.iter().filter(|client| client.transport == super::Transport::UnixSocket && client.trust().is_none() && !client.outbound.is_closed()).count());
        status["available_network"] = json!(self.settings.slots.saturating_sub(admission.reservation_count().saturating_add(pending)));
        status["live_connections"] = json!(clients.iter().filter(|client| !client.outbound.is_closed()).map(|client| client.row()).collect::<Vec<_>>());
        status["token_conflicts"] = json!(tokens.tokens().iter().filter(|token| !token.conflict_sources.is_empty()).map(|token| json!({"token_id":token.id,"sources":token.conflict_sources,"revoke_required":true,"revoke_prompt":format!("Revoke this token and issue separate replacements. {MANUAL}")})).collect::<Vec<_>>());
        status["devices"] = json!(tokens.tokens().iter().map(|token| json!({"token_id":token.id,"address":token.network_address,"security_layer":if token.device_key.is_some() {2} else {1},"revoke_required":!token.conflict_sources.is_empty(),"reserved":admission.has_reservation(&token.id)})).collect::<Vec<_>>());
        Ok(status)
    }

    pub fn connect(&self, transport: super::Transport) -> Arc<ClientHandle> {
        let client = self.new_client(transport);
        self.clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Arc::clone(&client));
        client
    }

    fn new_client(&self, transport: super::Transport) -> Arc<ClientHandle> {
        self.new_client_since(transport, Instant::now())
    }

    fn new_client_since(&self, transport: super::Transport, since: Instant) -> Arc<ClientHandle> {
        let trust = if transport.requires_auth() {
            None
        } else {
            Some(ClientTrust::Operator)
        };
        Arc::new(ClientHandle {
            id: self.registry.next_client_id(),
            transport,
            trust: Mutex::new(trust),
            tools: Mutex::new(Vec::new()),
            projects: Mutex::new(Vec::new()),
            token_id: Mutex::new(None),
            source: Mutex::new(None),
            peer_address: Mutex::new(None),
            reservation_hint: Mutex::new(None),
            pending_token: Mutex::new(None),
            device_challenge: Mutex::new(None),
            channel_binding: Mutex::new(None),
            encrypted: AtomicBool::new(false),
            transport_ready: AtomicBool::new(false),
            device_proved: AtomicBool::new(false),
            timed_out: AtomicBool::new(false),
            name: Mutex::new(String::new()),
            connected: since,
            rate: Mutex::new(Bucket::new(self.settings.rate_limit_per_client)),
            subscribed: Mutex::new(Vec::new()),
            outbound: Arc::new(Outbound::new(self.settings.ring_buffer)),
        })
    }

    pub fn unproved_for(&self, client: &ClientHandle) -> Option<Duration> {
        if client.trust().is_some() {
            return None;
        }
        let left = Duration::from_secs(self.settings.unauthenticated_secs).saturating_sub(client.connected.elapsed());
        if left.is_zero() && !client.timed_out.swap(true, Ordering::SeqCst) { self.authentication_failed(client); }
        Some(left)
    }

    pub fn disconnect(&self, client: &Arc<ClientHandle>) {
        for session_id in client
            .subscribed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
        {
            self.registry.detach_client(
                &session_id,
                client.id,
                crate::daemon::registry::CLIENT_LEFT,
            );
        }
        client.outbound.close();
        self.clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|c| c.id != client.id);
        let recipients: Vec<u64> = self.clients.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|held| !held.outbound.is_closed() && held.trust().is_some_and(|trust| super::server::may_receive_elicitation(trust, &self.settings.elicitation_trust))).map(|held| held.id).collect();
        let mut waiting = self.elicitations.lock().unwrap_or_else(|e| e.into_inner());
        waiting.retain(|_, pending| pending.answer.is_some() || recipients.contains(&pending.client_id));
        self.answered.notify_all();
    }

    pub fn elicit(&self, message: &str, schema: &Value) -> (super::elicitation::Outcome, Value) {
        use super::elicitation::Outcome;

        let asking = crate::sandbox::kill::owner_of_this_thread().0;
        let Some(client) = self.elicitation_recipient(asking.as_deref()) else {
            return (Outcome::NoRecipient, Value::Null);
        };
        let (message, meta) = match &asking {
            Some(session) => (format!("Session `{session}` asks: {message}"), json!({"session_id": session})),
            None => (message.to_string(), json!({})),
        };

        let id = self.next_request_id.fetch_add(1, Ordering::SeqCst);
        self.elicitations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                id,
                Pending {
                    client_id: client.id,
                    answer: None,
                },
            );
        client.outbound.push(
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": super::elicitation::METHOD,
                "params": {"message": message, "requestedSchema": schema, "_meta": meta},
            })
            .to_string(),
            None,
        );

        let deadline = Instant::now() + Duration::from_secs(self.settings.elicitation_timeout_secs);
        let mut waiting = self.elicitations.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            match waiting.get(&id).map(|pending| &pending.answer) {
                Some(Some(answer)) => {
                    let answer = answer.clone();
                    waiting.remove(&id);
                    drop(waiting);
                    return super::elicitation::read_client_answer(&answer);
                }
                None => {
                    drop(waiting);
                    return (Outcome::NoRecipient, Value::Null);
                }
                Some(None) => {}
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                waiting.remove(&id);
                drop(waiting);
                return (Outcome::TimedOut, Value::Null);
            }
            let (next, _) = self
                .answered
                .wait_timeout(waiting, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            waiting = next;
        }
    }

    fn elicitation_recipient(&self, session: Option<&str>) -> Option<Arc<ClientHandle>> {
        let clients = self.clients.lock().unwrap_or_else(|e| e.into_inner());
        let eligible: Vec<&Arc<ClientHandle>> = clients
            .iter()
            .filter(|client| {
                !client.outbound.is_closed()
                    && !self.away_and_locked_down(client)
                    && client.trust().is_some_and(|trust| {
                        super::server::may_receive_elicitation(
                            trust,
                            &self.settings.elicitation_trust,
                        ) && (trust != ClientTrust::Limited || session.is_some_and(|session| session_is_granted(&self.layout, client, trust, session)))
                    })
            })
            .collect();
        let watching = |client: &&Arc<ClientHandle>| {
            session.is_some_and(|session| {
                client.subscribed.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|s| s == session)
            })
        };
        eligible
            .iter()
            .copied()
            .find(|client| watching(client))
            .or_else(|| eligible.first().copied())
            .map(Arc::clone)
    }

    fn away_and_locked_down(&self, client: &ClientHandle) -> bool {
        network_transport(client.transport) && crate::daemon::devices::locked_down_unless_unchanged(self.layout.root())
    }

    pub fn watch_for_a_lockdown(self: &Arc<Self>) -> std::io::Result<()> {
        let provider = Arc::downgrade(self);
        std::thread::Builder::new().name("mcp-lockdown".into()).spawn(move || {
            while let Some(provider) = provider.upgrade() {
                provider.close_every_suspended_connection();
                drop(provider);
                std::thread::sleep(LOCKDOWN_WATCH);
            }
        })?;
        Ok(())
    }

    fn close_every_suspended_connection(&self) {
        let away: Vec<Arc<ClientHandle>> = self.clients.lock().unwrap_or_else(|e| e.into_inner()).iter()
            .filter(|client| network_transport(client.transport) && !client.outbound.is_closed())
            .cloned()
            .collect();
        for client in &away {
            if !self.cut_off_if_away_and_locked_down(client) { return; }
        }
    }

    fn cut_off_if_away_and_locked_down(&self, client: &ClientHandle) -> bool {
        if !self.away_and_locked_down(client) {
            return false;
        }
        if !client.outbound.is_closed() {
            client.outbound.push(Response::notification("server.disconnect", json!({"reason": AWAY_AND_SUSPENDED})).line(), None);
            client.outbound.close();
        }
        true
    }

    fn notice_for_a_waiting_call(&self, client: &ClientHandle, message: &str) {
        if !self.cut_off_if_away_and_locked_down(client) {
            client.outbound.push(Response::notification("notifications/message", json!({"level": "notice", "logger": "resolute", "data": message})).line(), None);
        }
    }

    pub fn settle_elicitation(&self, client: &ClientHandle, line: &str) -> bool {
        let Some((id, answer)) = super::elicitation::is_client_answer(line) else {
            return false;
        };
        let mut waiting = self.elicitations.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pending) = waiting
            .get_mut(&id)
            .filter(|pending| pending.client_id == client.id && client.trust().is_some() && !self.away_and_locked_down(client))
        {
            pending.answer = Some(answer);
            self.answered.notify_all();
            return true;
        }
        false
    }

    pub fn client_rows(&self) -> Vec<Value> {
        self.clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|c| c.row())
            .collect()
    }

    pub fn status(&self) -> Value {
        json!({
            "network_enabled": self.settings.network_enabled,
            "trusted_interfaces": self.settings.trusted_interfaces,
            "trusted_ranges": self.settings.trusted_ranges,
            "admission": self.admission.lock().unwrap_or_else(|e| e.into_inner()).status(self.settings.slots),
            "enabled": self.settings.enabled,
            "transports": self
                .settings
                .transports
                .iter()
                .map(|t| t.as_str())
                .collect::<Vec<_>>(),
            "unix_socket": self.settings.unix_socket.display().to_string(),
            "uptime_sec": self.started.elapsed().as_secs(),
            "clients": self.client_rows(),
            "tokens_issued": self.tokens.lock().unwrap_or_else(|e| e.into_inner()).tokens().len(),
            "tokens_unreadable": self.tokens.lock().unwrap_or_else(|e| e.into_inner()).why_unreadable(),
        })
    }

    pub fn disconnect_everyone(&self, reason: &str) {
        let everyone: Vec<Arc<ClientHandle>> = self.clients.lock().unwrap_or_else(|e| e.into_inner()).clone();
        for client in &everyone {
            client.outbound.push(Response::notification("server.disconnect", json!({"reason": reason})).line(), None);
            self.disconnect(client);
        }
    }

    pub fn reload_tokens(&self) -> usize {
        let store = Store::load(super::tokens::store_path(&self.layout));
        let live: Vec<String> = store.ids();
        *self.tokens.lock().unwrap_or_else(|e| e.into_inner()) = store;
        let _ = self.admission.lock().unwrap_or_else(|e| e.into_inner()).retain_tokens(&live);

        let stale: Vec<Arc<ClientHandle>> = self
            .clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|c| {
                let held = c.token_id.lock().unwrap_or_else(|e| e.into_inner()).clone()
                    .or_else(|| c.pending_token.lock().unwrap_or_else(|e| e.into_inner()).clone());
                match held {
                    Some(id) => !live.contains(&id),
                    None => false,
                }
            })
            .cloned()
            .collect();

        for client in &stale {
            client.outbound.push(
                Response::notification(
                    "server.disconnect",
                    json!({"reason": "The token this connection authenticated with was revoked."}),
                )
                .line(),
                None,
            );
            self.disconnect(client);
        }
        stale.len()
    }

    pub fn handle(&self, client: &Arc<ClientHandle>, request: &Request) -> Option<Response> {
        if client.outbound.is_closed() { return Some(request.fail(code::UNAUTHORIZED, &format!("This MCP connection has ended. Open a new connection and authenticate again. {}", super::admission::MANUAL))); }
        if request.is_notification() {
            return None;
        }

        if client.trust().is_some() {
            let mut global=self.global_rate.lock().unwrap_or_else(|e| e.into_inner());
            if !global.allow() {
                return Some(match &global.unavailable {
                    Some(why) => request.fail(code::INTERNAL_ERROR, &format!("This request was not admitted because its global rate could not be counted ({why}). Ask the operator to repair the reported counter or clock problem before retrying.")),
                    None => request.fail(code::RATE_LIMITED, "The MCP server is over its global rate limit. Back off and retry."),
                });
            }
        }
        if !client
            .rate
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .allow()
        {
            return Some(request.fail(
                code::RATE_LIMITED,
                &format!(
                    "Over the per-client rate limit of {} requests per second. Back off and retry.",
                    self.settings.rate_limit_per_client
                ),
            ));
        }

        match request.method.as_str() {
            "initialize" => return Some(self.initialize(client, request)),
            "ping" => return Some(request.ok(json!({}))),
            _ => {}
        }

        let Some(trust) = client.trust() else {
            return Some(request.fail(
                code::UNAUTHORIZED,
                "Not authenticated. Send `initialize` with a `token` parameter - \
                 generate one with `resolute mcp server token generate`.",
            ));
        };
        if self.away_and_locked_down(client) {
            return Some(request.fail(code::FORBIDDEN, AWAY_AND_SUSPENDED));
        }

        let (method, params) = match request.method.as_str() {
            super::roots::METHOD => {
                let roots: Vec<_> = self.settings.exposed_roots.iter().filter_map(|root| {
                    if trust != ClientTrust::Limited { return Some(root.clone()); }
                    let canonical = std::fs::canonicalize(root).ok()?;
                    if !canonical.is_dir() || !project_is_granted(client, trust, canonical.to_str()) { return None; }
                    Some(canonical)
                }).collect();
                return Some(request.ok(super::roots::reply_with(0, &roots)["result"].clone()));
            }
            "tools/list" => return Some(request.ok(json!({ "tools": self.tool_manifest(trust) }))),
            "tools/call" => {
                let Some(name) = request.str_param("name") else {
                    return Some(
                        request.fail(code::INVALID_PARAMS, "`name` is required for tools/call."),
                    );
                };
                let arguments = match request.params.get("arguments") {
                    None | Some(Value::Null) => serde_json::Map::new(),
                    Some(Value::Object(given)) => given.clone(),
                    Some(other) => {
                        return Some(request.fail(
                            code::INVALID_PARAMS,
                            &format!(
                                "`arguments` for tools/call is an object of named \
                                 values. This call sent {}.",
                                crate::tools::schema::type_name(other)
                            ),
                        ));
                    }
                };
                (name.to_string(), arguments)
            }
            other => (other.to_string(), request.params.clone()),
        };
        let named_a_tool = request.method == "tools/call";

        let inner = Request {
            id: request.id.clone(),
            method: method.clone(),
            params,
        };

        if category_of(&method).is_none() {
            return Some(match named_a_tool {
                true => request.fail(
                    code::INVALID_PARAMS,
                    &format!(
                        "`{method}` is not a tool this MCP server offers. `tools/list` \
                         names the ones it does."
                    ),
                ),
                false => request.fail(
                    code::METHOD_NOT_FOUND,
                    &format!("`{method}` is not a method this MCP server exposes."),
                ),
            });
        }
        if !may_call(trust, &method) {
            if super::server::is_prompt_write(&method) {
                return Some(request.fail(code::FORBIDDEN, &format!("`{method}` is not available to a `{}` client. {}", trust.as_str(), super::streaming::PROMPT_WRITE_DENIED)));
            }
            return Some(request.fail(
                code::FORBIDDEN,
                &format!(
                    "`{method}` is not available to a `{}` client.",
                    trust.as_str()
                ),
            ));
        }

        if matches!(method.as_str(), "tool.call" | "tool.read_resource") {
            if client.name().is_empty() {
                let claimed = client.name.lock().unwrap_or_else(|error| error.into_inner()).clone();
                if let Ok(config) = crate::config::load_for_the_daemon(self.layout.root()) {
                    let rules = super::broker::rules(&config);
                    if let Some(rule) = rules.iter().find(|rule| rule.source == claimed) {
                        return Some(request.fail(code::FORBIDDEN, &format!("Relay rule `{}` from `{claimed}` is not active for this client's unbound token. A display name does not grant relay identity. Issue and install a token with `resolute mcp server token generate --relay-source {claimed}` before using this relay.", rule.id)));
                    }
                }
            }
            if let Some(session_id) = inner.str_param("session_id")
                && let Err(reason) = super::broker::refuse_waiting_relay(session_id, &client.name()) {
                    return Some(request.fail(code::FORBIDDEN, &reason));
                }
        }
        let response = self.dispatch(client, trust, &inner);
        if named_a_tool
            && let Some(payload) = response.value().get("result") {
                let mut result = payload.as_object().cloned().unwrap_or_default();
                result.insert(
                    "content".into(),
                    json!([{ "type": "text", "text": payload.to_string() }]),
                );
                result.insert("isError".into(), json!(call_failed(payload)));
                return Some(request.ok(Value::Object(result)));
            }
        Some(response)
    }

    fn dispatch(&self, client: &Arc<ClientHandle>, trust: ClientTrust, r: &Request) -> Response {
        match r.method.as_str() {
            "session.start" => self.session_start(r),
            "session.list" => {
                let sessions: Vec<_> = self.registry.list().into_iter().filter(|row| {
                    row.get("session_id").and_then(Value::as_str).is_some_and(|id| session_is_granted(&self.layout, client, trust, id))
                }).collect();
                r.ok(json!({ "sessions": sessions }))
            },
            "session.attach" => self.session_attach(client, r),
            "session.stop" => self.session_stop(r),
            "session.status" => self.session_status(client, trust, r),

            "tool.list" => r.ok(json!({ "tools": self.tool_list(trust, client) })),
            "tool.call" => self.tool_call(client, trust, r),
            "tool.read_resource" => self.resource_read(client, trust, r),

            "memory.search" => self.memory_for_the_token(client, trust, r, "search"),
            "memory.summary" => self.memory_for_the_token(client, trust, r, "list"),

            "mode.list" => self.mode_list(r),
            "mode.activate" => self.mode_toggle(client, r, true),
            "mode.deactivate" => self.mode_toggle(client, r, false),
            "mode.status" => self.mode_status(client, trust, r),

            "chronicle.run" => self.chronicle_run(r),
            "chronicle.why" => self.chronicle_why(r),
            "chronicle.export" => self.chronicle_export(client, r),

            "events.subscribe" => self.events_subscribe(client, r),
            "events.replay" => self.events_replay(trust, client, r),

            "scoreboard.get" => self.scoreboard_get(client, trust, r),
            "scoreboard.history" => self.scoreboard_history(client, trust, r),

            "prompt.list" => self.prompts_for_the_token(client, trust, r, Self::prompt_list),
            "prompt.get" => self.prompts_for_the_token(client, trust, r, Self::prompt_get),
            "prompt.create" => self.pages_hear_prompts_changed(self.prompt_create(r)),
            "prompt.update" => self.pages_hear_prompts_changed(self.prompt_update(r)),
            "prompt.delete" => self.pages_hear_prompts_changed(self.prompt_delete(r)),

            other => r.fail(
                code::METHOD_NOT_FOUND,
                &format!("`{other}` is not a method this MCP server exposes."),
            ),
        }
    }

    fn prompts(&self) -> Result<crate::storage::prompts::Library, String> {
        let config = crate::config::load_for_cwd(self.layout.root()).map_err(|err| {
            format!(
                "the configuration did not load, so where the prompt library is kept \
                 (`stores.prompts`) is not known: {err}"
            )
        })?;
        crate::storage::prompts::Library::open_where_kept(
            &self.layout,
            &config,
            crate::storage::perms::Policy::configured_in(&config),
        )
        .map_err(|err| err.to_string())
    }

    fn pages_hear_prompts_changed(&self, answered: Response) -> Response {
        if answered.error_code().is_none() {
            self.registry.pages_hear(&crate::daemon::protocol::ServerMessage::StoreChanged {
                store: crate::storage::stores::Store::Prompts.key().to_string(),
            });
        }
        answered
    }

    fn prompt_id(r: &Request) -> Result<i64, Response> {
        let raw = r.str_param("id").map(str::to_string).or_else(|| {
            r.params
                .get("id")
                .and_then(Value::as_i64)
                .map(|n| n.to_string())
        });
        let Some(raw) = raw else {
            return Err(r.fail(code::INVALID_PARAMS, "`id` is required."));
        };
        raw.trim().parse::<i64>().map_err(|_| {
            r.fail(
                code::INVALID_PARAMS,
                &format!("`{raw}` is not a prompt id."),
            )
        })
    }

    fn prompts_for_the_token(&self, client: &ClientHandle, trust: ClientTrust, r: &Request, read: fn(&Self, &Request) -> Response) -> Response {
        match outside_the_tokens_tools(client, trust, crate::mcp::PROMPT_LIBRARY_TOOL, r) {
            Some(refused) => refused,
            None => read(self, r),
        }
    }

    fn prompt_list(&self, r: &Request) -> Response {
        let library = match self.prompts() {
            Ok(library) => library,
            Err(err) => return r.fail(code::INTERNAL_ERROR, &err),
        };
        let listed = match r.str_param("category") {
            Some(category) => library.list_prompts(category),
            None => library.all(),
        };
        match (listed, library.list_categories()) {
            (Ok(prompts), Ok(categories)) => r.ok(serde_json::json!({
                "categories": categories,
                "prompts": prompts.iter().map(prompt_json).collect::<Vec<_>>(),
            })),
            (Err(err), _) | (_, Err(err)) => r.fail(code::INTERNAL_ERROR, &err.to_string()),
        }
    }

    fn prompt_get(&self, r: &Request) -> Response {
        let id = match Provider::prompt_id(r) {
            Ok(id) => id,
            Err(response) => return response,
        };
        let library = match self.prompts() {
            Ok(library) => library,
            Err(err) => return r.fail(code::INTERNAL_ERROR, &err),
        };
        match library.get_prompt(id) {
            Ok(prompt) => r.ok(prompt_json(&prompt)),
            Err(err) => r.fail(code::INVALID_PARAMS, &err.to_string()),
        }
    }

    fn prompt_create(&self, r: &Request) -> Response {
        let (name, category, body) = match (
            r.required_str("name"),
            r.required_str("category"),
            r.required_str("body"),
        ) {
            (Ok(name), Ok(category), Ok(body)) => (name, category, body),
            (Err(response), _, _) | (_, Err(response), _) | (_, _, Err(response)) => {
                return response;
            }
        };
        let library = match self.prompts() {
            Ok(library) => library,
            Err(err) => return r.fail(code::INTERNAL_ERROR, &err),
        };
        match library.create_prompt(name, category, body) {
            Ok(id) => r.ok(serde_json::json!({"id": id.to_string()})),
            Err(err) => r.fail(code::INVALID_PARAMS, &err.to_string()),
        }
    }

    fn prompt_update(&self, r: &Request) -> Response {
        let id = match Provider::prompt_id(r) {
            Ok(id) => id,
            Err(response) => return response,
        };
        let name = r.str_param("name").map(str::to_string);
        let body = r.str_param("body").map(str::to_string);
        if name.is_none() && body.is_none() {
            return r.fail(
                code::INVALID_PARAMS,
                "`prompt.update` needs a `name`, a `body`, or both. Neither was sent.",
            );
        }
        let Some(updated_at) = r.params.get("updated_at").and_then(Value::as_i64) else {
            return r.fail(code::INVALID_PARAMS, "`prompt.update` needs the integer `updated_at` read from `prompt.get` or `prompt.list`. Read the prompt before editing it; nothing was saved.");
        };
        let library = match self.prompts() {
            Ok(library) => library,
            Err(err) => return r.fail(code::INTERNAL_ERROR, &err),
        };
        match library.update_prompt_since(id, updated_at, name.as_deref(), body.as_deref()) {
            Ok(prompt) => r.ok(prompt_json(&prompt)),
            Err(err) => r.fail(code::INVALID_PARAMS, &err.to_string()),
        }
    }

    fn prompt_delete(&self, r: &Request) -> Response {
        let id = match Provider::prompt_id(r) {
            Ok(id) => id,
            Err(response) => return response,
        };
        let Some(updated_at) = r.params.get("updated_at").and_then(Value::as_i64) else {
            return r.fail(code::INVALID_PARAMS, "`prompt.delete` needs the integer `updated_at` read from `prompt.get` or `prompt.list`. Read the prompt before deleting it; nothing was deleted.");
        };
        let library = match self.prompts() {
            Ok(library) => library,
            Err(err) => return r.fail(code::INTERNAL_ERROR, &err),
        };
        match library.delete_prompt_since(id, updated_at) {
            Ok(()) => r.ok(serde_json::json!({"deleted": id.to_string()})),
            Err(err) => r.fail(code::INVALID_PARAMS, &err.to_string()),
        }
    }

    fn session_start(&self, r: &Request) -> Response {
        let project_path = match project_directory(r) {
            Ok(path) => path,
            Err(response) => return response,
        };
        let task = r.str_param("task").map(str::to_string);
        match self.registry.start_for_a_client(&project_path, task) {
            Ok(id) => r.ok(json!({ "session_id": id })),
            Err(message) => r.fail(code::INTERNAL_ERROR, &message),
        }
    }

    fn session_attach(&self, client: &Arc<ClientHandle>, r: &Request) -> Response {
        self.subscribe(client, r, "session.attach")
    }

    fn session_stop(&self, r: &Request) -> Response {
        let id = match r.required_str("session_id") {
            Ok(id) => id.to_string(),
            Err(response) => return response,
        };
        match self.registry.end(&id) {
            Ok(timing) => r.ok(json!({
                "session_id": id,
                "stopped": true,
                "closing": timing.as_str(),
            })),
            Err(message) => r.fail(code::INVALID_PARAMS, &message),
        }
    }

    fn session_status(&self, client: &ClientHandle, trust: ClientTrust, r: &Request) -> Response {
        let id = match r.required_str("session_id") {
            Ok(id) => id.to_string(),
            Err(response) => return response,
        };
        if let Some(refused) = outside_the_tokens_session(&self.layout, client, trust, &id, r) { return refused; }
        match self.registry.status(&id) {
            Ok(row) => r.ok(status_as_seen_by(trust, row)),
            Err(message) => r.fail(code::INVALID_PARAMS, &message),
        }
    }

    fn tool_list(&self, trust: ClientTrust, client: &Arc<ClientHandle>) -> Vec<Value> {
        let all = crate::tools::surface::declared();
        match trust {
            ClientTrust::Operator | ClientTrust::Monitor => all,
            ClientTrust::Limited => {
                let allowed = client
                    .tools
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                all.into_iter()
                    .filter(|t| {
                        t.pointer("/function/name")
                            .and_then(Value::as_str)
                            .is_some_and(|name| allowed.iter().any(|a| a == name))
                    })
                    .collect()
            }
        }
    }

    fn tool_call(&self, client: &Arc<ClientHandle>, trust: ClientTrust, r: &Request) -> Response {
        let session_id = match r.required_str("session_id") {
            Ok(id) => id.to_string(),
            Err(response) => return response,
        };
        if let Some(refused) = outside_the_tokens_session(&self.layout, client, trust, &session_id, r) { return refused; }
        let tool = match r.required_str("tool") {
            Ok(tool) => tool.to_string(),
            Err(response) => return response,
        };

        if let Some(refused) = outside_the_tokens_tools(client, trust, &tool, r) {
            return refused;
        }

        if !crate::tools::surface::is_documented(&tool)
            && crate::mcp::stdio::split_qualified(&tool).is_none()
        {
            return r.fail(
                code::INVALID_PARAMS,
                &format!("`{tool}` is not a tool this build implements."),
            );
        }

        let mut args = match r.params.get("arguments") {
            None | Some(Value::Null) => serde_json::Map::new(),
            Some(Value::Object(args)) => args.clone(),
            Some(_) => return r.fail(code::INVALID_PARAMS, "`arguments` is an object of the tool's named arguments."),
        };
        if let Err(message) = self.registry.takes_external_calls(&session_id) {
            return r.fail(code::INVALID_PARAMS, &message);
        }

        if trust == ClientTrust::Limited && tool == crate::memory::TOOL {
            let project = self.registry.project_key_of_a_running_session(&session_id).map(|path| path.to_string_lossy().into_owned());
            if let Some(refused) = outside_the_tokens_projects(client, trust, project.as_deref(), r) {
                return refused;
            }
            if args.get("partition").is_some_and(|value| value.as_str() != Some("project")) {
                return r.fail(code::FORBIDDEN, "A limited token can read only the project memory partition. The operator reviews agent memory in their own client; this client requests partition project. Manual: MCP.");
            }
            args.insert("partition".into(), json!("project"));
        }

        match self.registry.external_call(
            &session_id,
            &client.label(),
            &client.name(),
            &tool,
            args,
            Duration::from_secs(self.settings.call_timeout_secs),
            &|message| self.notice_for_a_waiting_call(client, message),
            &|| self.cut_off_if_away_and_locked_down(client) || client.outbound.is_closed(),
        ) {
            Ok(payload) => r.ok(payload),
            Err(message) => r.fail(code::INTERNAL_ERROR, &message),
        }
    }

    fn resource_read(&self, client: &Arc<ClientHandle>, trust: ClientTrust, r: &Request) -> Response {
        let session_id = match r.required_str("session_id") {
            Ok(id) => id.to_string(),
            Err(response) => return response,
        };
        if let Some(refused) = outside_the_tokens_session(&self.layout, client, trust, &session_id, r) { return refused; }
        let server = match r.required_str("server") {
            Ok(server) => server.to_string(),
            Err(response) => return response,
        };
        let uri = match r.required_str("uri") {
            Ok(uri) => uri.to_string(),
            Err(response) => return response,
        };
        if let Some(refused) = outside_the_tokens_tools(client, trust, super::RESOURCE_RELAY_TOOL, r) {
            return refused;
        }
        if let Err(message) = self.registry.status(&session_id).and_then(|_| self.registry.takes_external_calls(&session_id)) {
            return r.fail(code::INVALID_PARAMS, &message);
        }
        let mut args = serde_json::Map::new();
        args.insert("server".into(), json!(server));
        args.insert("uri".into(), json!(uri));
        match self.registry.external_call(
            &session_id,
            &client.label(),
            &client.name(),
            super::RESOURCE_RELAY_CONTROL,
            args,
            Duration::from_secs(self.settings.call_timeout_secs),
            &|message| self.notice_for_a_waiting_call(client, message),
            &|| self.cut_off_if_away_and_locked_down(client) || client.outbound.is_closed(),
        ) {
            Ok(payload) => r.ok(payload),
            Err(message) => r.fail(code::INTERNAL_ERROR, &message),
        }
    }

    fn memory_for_the_token(&self, client: &ClientHandle, trust: ClientTrust, r: &Request, action: &str) -> Response {
        match outside_the_tokens_tools(client, trust, crate::memory::TOOL, r) {
            Some(refused) => refused,
            None => self.memory(client, trust, r, action),
        }
    }

    fn memory(&self, client: &ClientHandle, trust: ClientTrust, r: &Request, action: &str) -> Response {
        let project_path = match project_directory(r) {
            Ok(path) => path,
            Err(response) => return response,
        };
        if let Some(refused) = outside_the_tokens_projects(client, trust, Some(&project_path), r) {
            return refused;
        }
        let mut args = Map::new();
        args.insert("action".into(), Value::from(action));
        if trust == ClientTrust::Limited {
            args.insert("partition".into(), json!("project"));
        }
        if action == "search" {
            match r.required_str("query") {
                Ok(query) => {
                    args.insert("query".into(), Value::from(query));
                }
                Err(response) => return response,
            }
        }
        match crate::memory::tool::run(&self.layout, &project_path, "mcp", None, &args) {
            Ok(result) => r.ok(Value::Object(result)),
            Err(message) => r.fail(code::INTERNAL_ERROR, &message),
        }
    }

    fn mode_list(&self, r: &Request) -> Response {
        let (modes, unreadable) = crate::daemon::modeswitch::installed_and_not_loaded(&self.layout);
        r.ok(json!({ "modes": modes, "unreadable": unreadable }))
    }

    fn mode_toggle(&self, client: &ClientHandle, r: &Request, activate: bool) -> Response {
        let session_id = match r.required_str("session_id") {
            Ok(id) => id.to_string(),
            Err(response) => return response,
        };
        let mode = match r.required_str("mode") {
            Ok(mode) => mode.to_string(),
            Err(response) => return response,
        };
        if network_transport(client.transport)
            && crate::daemon::levels::a_mode_switch_needs(&self.layout, &mode, activate) == crate::daemon::levels::Level::Admin
        {
            let typed = crate::daemon::modeswitch::the_typed_switch(&mode, activate);
            return r.fail(code::FORBIDDEN, &format!(
                "`{}` of `{mode}` needs admin, and a connection over the network acts at most at write, whatever its token. \
                 Make this change from this machine: through a client on the stdio or Unix socket transport, or by typing `{typed}` in the \
                 session's terminal. Manual: MCP.",
                r.method
            ));
        }
        match crate::daemon::modeswitch::switch_mode_from(
            &self.registry,
            &self.layout,
            &session_id,
            &mode,
            activate,
            &client.label(),
        ) {
            Ok(data) => r.ok(data),
            Err(refusal) if refusal.is_the_callers_fault() => {
                r.fail(code::INVALID_PARAMS, refusal.message())
            }
            Err(refusal) => r.fail(code::INTERNAL_ERROR, refusal.message()),
        }
    }

    fn mode_status(&self, client: &ClientHandle, trust: ClientTrust, r: &Request) -> Response {
        let session_id = match r.required_str("session_id") {
            Ok(id) => id.to_string(),
            Err(response) => return response,
        };
        if let Some(refused) = outside_the_tokens_session(&self.layout, client, trust, &session_id, r) { return refused; }
        match self.registry.status(&session_id) {
            Ok(row) => r.ok(json!({
                "session_id": session_id,
                "modes": crate::daemon::modeswitch::active_modes(&row),
            })),
            Err(message) => r.fail(code::INVALID_PARAMS, &message),
        }
    }

    fn events_subscribe(&self, client: &Arc<ClientHandle>, r: &Request) -> Response {
        self.subscribe(client, r, "events.subscribe")
    }

    fn subscribe(&self, client: &Arc<ClientHandle>, r: &Request, what: &str) -> Response {
        let session_id = match r.required_str("session_id") {
            Ok(id) => id.to_string(),
            Err(response) => return response,
        };
        let trust = client.trust().unwrap_or(ClientTrust::Limited);
        let project = session_project(&self.layout, &session_id);
        if let Some(refused) = outside_the_tokens_projects(client, trust, project.as_deref(), r) {
            return refused;
        }
        {
            let subscribed = client.subscribed.lock().unwrap_or_else(|e| e.into_inner());
            if subscribed.iter().any(|s| s == &session_id) {
                return r.ok(json!({
                    "session_id": session_id,
                    "subscribed": true,
                    "already": true,
                }));
            }
        }
        let sink: Arc<dyn crate::daemon::registry::Sink> = Arc::new(SubscriptionSink {
            client: Arc::clone(client),
            layout: self.layout.clone(),
        });
        if network_transport(client.transport)
            && client.trust() == Some(ClientTrust::Operator)
            && !self.registry.is_running_here(&session_id)
            && let Some(what) = crate::daemon::levels::what_a_pickup_is_refused_for(self.registry.home(), &session_id)
        {
            return r.fail(code::FORBIDDEN, &format!(
                "Session {session_id} is not running here, and picking it up again means {what} which needs admin; a connection over the network \
                 acts at most at write, whatever its token. Pick it up from this machine: through a client on the stdio or Unix socket transport, \
                 or with `resolute resume {session_id}`. Manual: MCP."
            ));
        }
        let attach = match client.trust() {
            Some(ClientTrust::Operator) => crate::daemon::registry::Registry::attach_as,
            _ => crate::daemon::registry::Registry::watch_as,
        };
        match attach(
            &self.registry,
            &session_id,
            client.id,
            crate::daemon::protocol::View::Events,
            sink,
            80,
            24,
            crate::daemon::registry::Remedy::Method,
        ) {
            Ok(role) => {
                client
                    .subscribed
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(session_id.clone());
                r.ok(json!({
                    "session_id": session_id,
                    "subscribed": true,
                    "role": role.as_str(),
                    "method": what,
                }))
            }
            Err(message) => {
                match crate::storage::presence::at(&self.layout.session_meta(&session_id)) {
                    crate::storage::presence::Presence::Unexaminable(_) => {
                        r.fail(code::INTERNAL_ERROR, &message)
                    }
                    _ => r.fail(code::INVALID_PARAMS, &message),
                }
            }
        }
    }

    fn chronicle_run(&self, r: &Request) -> Response {
        let session_id = match r.required_str("session_id") {
            Ok(id) => id.to_string(),
            Err(response) => return response,
        };
        let (from, limit) =
            crate::chronicle::read::asked_for(r.u64_param("from_seq"), r.u64_param("limit"));
        match crate::chronicle::read::run(&self.layout, &session_id, from, limit) {
            Ok(document) => r.ok(document),
            Err(refusal) if refusal.is_the_callers_fault() => {
                r.fail(code::INVALID_PARAMS, refusal.message())
            }
            Err(refusal) => r.fail(code::INTERNAL_ERROR, refusal.message()),
        }
    }

    fn chronicle_why(&self, r: &Request) -> Response {
        let session_id = match r.required_str("session_id") {
            Ok(id) => id.to_string(),
            Err(response) => return response,
        };
        let Some(seq) = r.u64_param("seq") else {
            return r.fail(
                code::INVALID_PARAMS,
                "`seq` is the sequence number of the event to explain.",
            );
        };
        let path = self.layout.session_events(&session_id);
        if let Err(err) = std::fs::metadata(&path) {
            return match err.kind() {
                std::io::ErrorKind::NotFound => r.fail(
                    code::INVALID_PARAMS,
                    &format!("No event log for session {session_id}."),
                ),
                _ => r.fail(
                    code::INTERNAL_ERROR,
                    &crate::chronicle::read::unreadable_log(&session_id, &err),
                ),
            };
        }
        let guard = crate::storage::lock::exclusive(&path);
        let read = crate::storage::atomic::read_lines(&path);
        drop(guard);
        let read = match read {
            Ok(read) => read,
            Err(err) => {
                let said = crate::chronicle::read::unreadable_log(&session_id, &err);
                return r.fail(code::INTERNAL_ERROR, &said);
            }
        };
        let mut events = Vec::new();
        let mut unreadable = u64::from(read.torn_tail);
        for line in read.lines.iter().filter(|line| !line.trim().is_empty()) {
            match crate::events::Event::from_json(line) {
                Ok(event) => events.push(event),
                Err(_) => unreadable += 1,
            }
        }
        match crate::chronicle::why::why(&events, seq) {
            Ok(explanation) => r.ok(explanation.to_json()),
            Err(crate::chronicle::why::Refusal::NoSuchEvent { seq }) if unreadable > 0 => r.fail(
                code::INVALID_PARAMS,
                &format!(
                    "This log holds no event {seq} that could be read. {unreadable} line(s) \
                     of it are not events, so it cannot be said whether {seq} is among them."
                ),
            ),
            Err(refusal) => r.fail(code::INVALID_PARAMS, &refusal.message()),
        }
    }

    fn chronicle_export(&self, client: &ClientHandle, r: &Request) -> Response {
        if network_transport(client.transport) {
            return r.fail(code::FORBIDDEN, &format!(
                "`{}` writes a file on this machine at a path the caller names, and a connection over the network does not choose \
                 where files are written here, whatever its token. Export from this machine: through a client on the stdio or Unix \
                 socket transport. Manual: MCP.",
                r.method
            ));
        }
        let session_id = match r.required_str("session_id") {
            Ok(id) => id.to_string(),
            Err(response) => return response,
        };
        let to = match r.required_str("to") {
            Ok(to) => std::path::PathBuf::from(to),
            Err(response) => return response,
        };
        if !to.is_absolute() {
            return r.fail(
                code::INVALID_PARAMS,
                "`to` is the absolute path of the file to write. The export is a file \
                 the operator names and their own tooling moves.",
            );
        }
        match crate::chronicle::export::write(
            &self.layout,
            &session_id,
            &to,
            crate::storage::perms::Policy::default(),
        ) {
            Ok(written) => r.ok(json!({
                "path": written.path.display().to_string(),
                "bytes": written.bytes,
                "events": written.events,
                "payloads_carried": written.blobs,
                "payloads_named_without_content": written.blobs_absent,
                "unreadable_lines": written.unreadable,
                "truncated": written.truncated,
                "chain_state": crate::chronicle::export::chain_state(&written.verdict),
                "chain_covers_whole_log": match crate::chronicle::export::chained_from(
                    &written.verdict,
                ) {
                    Some(before) => serde_json::Value::Bool(before == 0),
                    None => serde_json::Value::Null,
                },
                "chain_unchained_lines_before": crate::chronicle::export::chained_from(
                    &written.verdict,
                ),
                "fingerprint": written.fingerprint,
                "recorded_at_seq": match &written.recorded {
                    Ok(seq) => serde_json::Value::from(*seq),
                    Err(_) => serde_json::Value::Null,
                },
                "not_recorded": match &written.recorded {
                    Ok(_) => serde_json::Value::Null,
                    Err(why) => serde_json::Value::String(why.clone()),
                },
                "says": written.sentence(),
            })),
            Err(err) => {
                use crate::chronicle::export::Error;
                let which = match err {
                    Error::NoSuchSession { .. }
                    | Error::NotASession { .. }
                    | Error::Occupied { .. }
                    | Error::NotAPath { .. }
                    | Error::NoParent { .. }
                    | Error::NotADirectory { .. }
                    | Error::NotExaminable { .. }
                    | Error::NotNamedPlainly { .. }
                    | Error::NotWritable { .. }
                    | Error::Unusable { .. } => code::INVALID_PARAMS,
                    Error::TooLarge { .. } => code::INVALID_PARAMS,
                    Error::Protected { .. } => code::FORBIDDEN,
                    Error::NoRoom { .. } | Error::Io(_) => code::INTERNAL_ERROR,
                };
                r.fail(which, &err.to_string())
            }
        }
    }

    fn events_replay(
        &self,
        trust: ClientTrust,
        client: &Arc<ClientHandle>,
        r: &Request,
    ) -> Response {
        let session_id = match r.required_str("session_id") {
            Ok(id) => id.to_string(),
            Err(response) => return response,
        };
        let project = session_project(&self.layout, &session_id);
        if let Some(refused) = outside_the_tokens_projects(client, trust, project.as_deref(), r) {
            return refused;
        }
        let from = r.u64_param("from_seq").unwrap_or(0);
        let limit = r.u64_param("limit").unwrap_or(1000).clamp(1, 10_000) as usize;

        let path = self.layout.session_events(&session_id);
        let text = match crate::storage::atomic::read_regular_text(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return r.fail(
                    code::INVALID_PARAMS,
                    &format!("No event log for session {session_id}."),
                );
            }
            Err(err) => {
                let said = crate::chronicle::read::unreadable_log(&session_id, &err);
                return r.fail(code::INTERNAL_ERROR, &said);
            }
        };
        let tools = client
            .tools
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut events = Vec::new();
        let mut truncated = false;
        let mut unreadable = 0usize;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let Ok(value) = serde_json::from_str::<Value>(line) else {
                unreadable += 1;
                continue;
            };
            if value.get("seq").and_then(Value::as_u64).unwrap_or(0) < from {
                continue;
            }
            if let Some(filtered) = filter_event(trust, &tools, &value) {
                if events.len() >= limit {
                    truncated = true;
                    break;
                }
                events.push(filtered);
            }
        }
        r.ok(json!({
            "session_id": session_id,
            "from_seq": from,
            "events": events,
            "truncated": truncated,
            "unreadable": unreadable,
        }))
    }

    fn scoreboard_get(&self, client: &ClientHandle, trust: ClientTrust, r: &Request) -> Response {
        let project_path = match r.required_str("project_path") {
            Ok(path) => path.to_string(),
            Err(response) => return response,
        };
        let root = std::path::PathBuf::from(&project_path);
        let canonical = std::fs::canonicalize(&root).ok();
        if let Some(refused) = outside_the_tokens_projects(client, trust, canonical.as_deref().and_then(std::path::Path::to_str), r) { return refused; }
        let root = canonical.unwrap_or(root);
        let held = match held_project(&root) {
            Ok(held) => held,
            Err(refused) => return r.fail(refused.code, &refused.message),
        };
        let through = crate::tools::beneath::descriptor_path(&held);
        let project = match load_project(&root, &through) {
            Ok(project) => project,
            Err(refused) => return r.fail(refused.code, &refused.message),
        };
        let read = read_history(&self.layout, &root, &through, &project.name);
        let entries = read.entries;
        let latest: Vec<(String, Value, u64)> =
            crate::reporting::history::latest_per_metric(&entries)
                .into_iter()
                .map(|(name, value, ts)| (name, value, epoch_of(&ts)))
                .collect();
        let board =
            crate::reporting::scoreboard::Scoreboard::project_from(&project, &latest, now_epoch());
        let mut json = board.to_json(|ts| crate::events::clock::iso8601(ts as i64));
        if let Some(map) = json.as_object_mut() {
            map.insert("unread_history_lines".into(), json!(read.unread_lines));
            map.insert("recovered_history_reports".into(), json!(read.recovered));
            map.insert("unread_session_lines".into(), json!(read.unread_session_lines));
            map.insert("unread_session_logs".into(), json!(read.unread_session_logs));
            if let Some(reason) = &read.unreadable {
                map.insert("history_unreadable".into(), json!(reason));
            }
        }
        r.ok(json)
    }

    fn scoreboard_history(&self, client: &ClientHandle, trust: ClientTrust, r: &Request) -> Response {
        let project_path = match r.required_str("project_path") {
            Ok(path) => path.to_string(),
            Err(response) => return response,
        };
        let metric = match r.required_str("metric") {
            Ok(metric) => metric.to_string(),
            Err(response) => return response,
        };
        let limit = r
            .u64_param("limit")
            .unwrap_or(crate::reporting::history::DEFAULT_LIMIT as u64)
            .clamp(1, 10_000) as usize;
        let root = std::path::PathBuf::from(&project_path);
        let canonical = std::fs::canonicalize(&root).ok();
        if let Some(refused) = outside_the_tokens_projects(client, trust, canonical.as_deref().and_then(std::path::Path::to_str), r) { return refused; }
        let root = canonical.unwrap_or(root);
        let held = match held_project(&root) {
            Ok(held) => held,
            Err(refused) => return r.fail(refused.code, &refused.message),
        };
        let through = crate::tools::beneath::descriptor_path(&held);
        let project = match load_project(&root, &through) {
            Ok(project) => project,
            Err(refused) => return r.fail(refused.code, &refused.message),
        };
        let read = read_history(&self.layout, &root, &through, &project.name);
        let entries = read.entries;
        let mut answer = json!({
            "project_path": project_path,
            "metric": metric,
            "unread_history_lines": read.unread_lines,
            "recovered_history_reports": read.recovered,
            "unread_session_lines": read.unread_session_lines,
            "unread_session_logs": read.unread_session_logs,
            "total": crate::reporting::history::reports_of_metric(&entries, &metric),
            "history": crate::reporting::history::history(&entries, &metric, limit)
                .iter()
                .map(crate::reporting::history::HistoryEntry::to_json)
                .collect::<Vec<_>>(),
        });
        if let Some(reason) = &read.unreadable
            && let Some(map) = answer.as_object_mut()
        {
            map.insert("history_unreadable".into(), json!(reason));
        }
        r.ok(answer)
    }

    pub fn accepts_bearer(&self, presented: &str) -> bool {
        self.tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .verify(presented)
            .is_some()
    }

    fn authenticate_client(&self, client: &Arc<ClientHandle>, request: &Request) -> Authentication {
        use super::admission::{DeviceChallenge, MANUAL, Source};
        if self.unproved_for(client).is_some_and(|left| left.is_zero()) {
            return Authentication::Refused(code::UNAUTHORIZED, format!("The authentication window expired. {MANUAL}"), false);
        }
        let source = client.source.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(source) = &source
            && let Err(why) = self.admission.lock().unwrap_or_else(|e| e.into_inner()).permits_existing(source, super::admission::now()) {
            return Authentication::Refused(code::FORBIDDEN, why, false);
        }
        let Some(presented) = request.str_param("token") else {
            return Authentication::Refused(code::UNAUTHORIZED, format!("This transport requires authentication. Send initialize with a token parameter; the owner issues it with resolute mcp server token generate. {MANUAL}"), false);
        };
        let mut tokens = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        let Some(mut token) = tokens.verify(presented).cloned() else {
            return Authentication::Refused(code::UNAUTHORIZED, format!("That token is not valid. {MANUAL}"), true);
        };
        let mut admission = self.admission.lock().unwrap_or_else(|why| why.into_inner());
        let clients = self.clients.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if client.outbound.is_closed() { return Authentication::Refused(code::UNAUTHORIZED, format!("This MCP connection has ended. Open a new connection and authenticate again. {MANUAL}"), false); }
        let held = client.token_id.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if held.as_deref() == Some(token.id.as_str()) { return Authentication::Ready; }
        if held.is_some() {
            *client.trust.lock().unwrap_or_else(|e| e.into_inner()) = None;
            client.tools.lock().unwrap_or_else(|e| e.into_inner()).clear();
            client.projects.lock().unwrap_or_else(|e| e.into_inner()).clear();
            *client.token_id.lock().unwrap_or_else(|e| e.into_inner()) = None;
            *client.device_challenge.lock().unwrap_or_else(|e| e.into_inner()) = None;
            client.device_proved.store(false, Ordering::SeqCst);
        }
        *client.pending_token.lock().unwrap_or_else(|e| e.into_inner()) = Some(token.id.clone());
        if let Some(public_key) = &token.device_key {
            let Some(source) = &source else { return Authentication::Refused(code::FORBIDDEN, format!("The device key cannot be checked without the connection's actual source. {MANUAL}"), false); };
            if let Some(nonce) = request.str_param("nonce") {
                let challenge = client.device_challenge.lock().unwrap_or_else(|e| e.into_inner()).take();
                if !challenge.is_some_and(|challenge| challenge.verify(&token.id, source, client.id, (nonce, request.str_param("signature").unwrap_or(""), request.str_param("channel_binding")), public_key)) {
                    return Authentication::Refused(code::UNAUTHORIZED, format!("The MCP device-key proof is wrong, expired or already used. Ask for a fresh challenge and sign it with this device's paired private key. {MANUAL}"), true);
                }
                client.device_proved.store(true, Ordering::SeqCst);
            } else {
                if client.encrypted.load(Ordering::SeqCst) && client.channel_binding.lock().unwrap_or_else(|why| why.into_inner()).is_none() {
                    return Authentication::Refused(code::INTERNAL_ERROR, format!("The encrypted MCP connection has no device-proof binding. Reconnect using the configured encrypted endpoint. {MANUAL}"), false);
                }
                let challenge = match DeviceChallenge::issue(&token.id, source, client.id, client.channel_binding.lock().unwrap_or_else(|why| why.into_inner()).clone()) { Ok(challenge) => challenge, Err(why) => return Authentication::Refused(code::INTERNAL_ERROR, why, false) };
                let value = challenge.value();
                *client.device_challenge.lock().unwrap_or_else(|e| e.into_inner()) = Some(challenge);
                return Authentication::Challenge(value);
            }
        }
        let address = if network_transport(client.transport) {
            let address = (*client.peer_address.lock().unwrap_or_else(|why| why.into_inner())).or(match &source { Some(Source::Network(address)) => Some(*address), _ => None });
            let Some(address) = address else { return Authentication::Refused(code::FORBIDDEN, format!("A network MCP connection needs its actual source address. {MANUAL}"), false); };
            if token.network_address.is_none() && admission.has_reservation(&token.id) {
                token.network_address = admission.network_origin(&token.id);
            }
            Some(address)
        } else { None };
        let address_changed = address.is_some_and(|address| token.network_address.is_some_and(|approved| approved != address));
        if address_changed && let Err(why) = admission.new_address(&token.id, address.unwrap()) {
            return Authentication::Refused(code::FORBIDDEN, why, false);
        }
        let holders: Vec<_> = clients.iter().filter(|held| held.id != client.id && !held.outbound.is_closed() && held.trust().is_some() && (token.device_key.is_none() || held.device_proved.load(Ordering::SeqCst)) && held.token_id.lock().unwrap_or_else(|why| why.into_inner()).as_deref() == Some(token.id.as_str())).collect();
        if !holders.is_empty() {
            let mut sources: Vec<_> = holders.iter().filter_map(|held| held.source.lock().unwrap_or_else(|why| why.into_inner()).as_ref().map(Source::source_id)).collect();
            sources.push(source.as_ref().map(Source::source_id).unwrap_or_else(|| "local transport".into()));
            for held in &holders {
                held.outbound.close();
                *held.trust.lock().unwrap_or_else(|why| why.into_inner()) = None;
            }
            if let Err(why) = tokens.record_conflict(&token.id, &sources) { return Authentication::Refused(code::FORBIDDEN, format!("The token conflict could not be saved: {why}. The owner must repair the token record and revoke this credential before restarting MCP. {MANUAL}"), true); }
            if let Some(address) = address && let Err(why) = admission.new_address(&token.id, address) { return Authentication::Refused(code::FORBIDDEN, why, true); }
            return Authentication::Refused(code::FORBIDDEN, format!("Two holders presented this MCP token. Both are refused and the token is held. The owner must revoke it with resolute mcp server network revoke TOKEN and issue separate replacement tokens. The conflict and source addresses appear in the MCP network list. {MANUAL}"), true);
        }
        if !token.conflict_sources.is_empty() {
            return Authentication::Refused(code::FORBIDDEN, format!("This MCP token is held after a two-holder conflict. The owner must revoke it and issue a replacement token before this device reconnects. {MANUAL}"), true);
        }
        if address_changed {
            return Authentication::Refused(code::FORBIDDEN, format!("This token was used from a new address. It is held until the owner approves the intended address or revokes the token. {MANUAL}"), true);
        }
        if let Some(address) = address {
            let other_pending = pending_network_places(&clients, &admission).saturating_sub(usize::from(pending_network_place(client, &admission)));
            let already_reserved = admission.has_reservation(&token.id);
            if let Err(why) = admission.reserve(&token.id, self.settings.slots, source.as_ref(), other_pending) { return Authentication::Refused(code::FORBIDDEN, why, false); }
            if let Err(why) = tokens.bind_first_address(&token.id, address) {
                let rollback = if already_reserved { Ok(()) } else { admission.release(&token.id) };
                return Authentication::Refused(code::FORBIDDEN, format!("The token address could not be saved: {why}. Check the token record and release any unused reservation before retrying. {} {MANUAL}", rollback.err().map(|why| format!("The new reservation also could not be released: {why}.")).unwrap_or_default()), false);
            }
        }
        *client.trust.lock().unwrap_or_else(|e| e.into_inner()) = Some(token.trust);
        *client.tools.lock().unwrap_or_else(|e| e.into_inner()) = token.tools;
        *client.projects.lock().unwrap_or_else(|e| e.into_inner()) = token.projects;
        *client.token_id.lock().unwrap_or_else(|e| e.into_inner()) = Some(token.id);
        *client.pending_token.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Authentication::Ready
    }

    fn initialize(&self, client: &Arc<ClientHandle>, r: &Request) -> Response {
        if let Some(name) = r
            .params
            .get("clientInfo")
            .and_then(|i| i.get("name"))
            .and_then(Value::as_str)
        {
            *client.name.lock().unwrap_or_else(|e| e.into_inner()) = name.to_string();
        }

        if client.transport.requires_auth() {
            match self.authenticate_client(client, r) {
                Authentication::Ready => {},
                Authentication::Challenge(challenge) => return r.ok(json!({"authenticated":false,"device_challenge":challenge,"protocolVersion":rpc::PROTOCOL_VERSION})),
                Authentication::Refused(code, message, strike) => {
                    if strike { self.authentication_failed(client); }
                    return r.fail(code, &message);
                }
            }
        }

        let trust = client.trust().unwrap_or(ClientTrust::Monitor);
        r.ok(json!({
            "protocolVersion": rpc::PROTOCOL_VERSION,
            "serverInfo": {
                "name": "resolute",
                "version": env!("CARGO_PKG_VERSION"),
            },
            "capabilities": {
                "tools": { "listChanged": false },
            },
            "source": crate::license::offer_json(),
            "trust": trust.as_str(),
            "categories": super::server::CATEGORIES
                .iter()
                .map(|c| category_name(*c))
                .collect::<Vec<_>>(),
        }))
    }

    fn tool_manifest(&self, trust: ClientTrust) -> Vec<Value> {
        METHODS
            .iter()
            .filter(|m| may_call(trust, m.name))
            .map(|m| {
                json!({
                    "name": m.name,
                    "description": m.description,
                    "inputSchema": {
                        "type": "object",
                        "properties": m
                            .params
                            .iter()
                            .map(|(name, ty, doc)| {
                                (
                                    (*name).to_string(),
                                    json!({"type": ty, "description": doc}),
                                )
                            })
                            .collect::<Map<String, Value>>(),
                        "required": m
                            .required
                            .iter()
                            .map(|n| Value::from(*n))
                            .collect::<Vec<_>>(),
                    },
                })
            })
            .collect()
    }
}

fn now_epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

use crate::reporting::history::epoch_of;

pub struct Refused {
    code: i64,
    message: String,
}

fn no_scoreboard(root: &std::path::Path) -> Refused {
    Refused {
        code: code::INVALID_PARAMS,
        message: format!(
            "{} has no .resolute/project.toml, so it has no scoreboard. The operator writes one, or restores the one that was there, and retries. The manual explains this under \"The project definition\".",
            root.display()
        ),
    }
}

#[cfg(test)]
thread_local! {
    static AFTER_THE_PROJECT_IS_HELD: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn with_a_change_after_the_project_is_held<T>(change: impl FnOnce() + 'static, run: impl FnOnce() -> T) -> T {
    AFTER_THE_PROJECT_IS_HELD.with(|held| *held.borrow_mut() = Some(Box::new(change)));
    let ran = run();
    AFTER_THE_PROJECT_IS_HELD.with(|held| *held.borrow_mut() = None);
    ran
}

fn held_project(root: &std::path::Path) -> Result<std::fs::File, Refused> {
    let held = crate::tools::beneath::directory_beneath(std::path::Path::new("/"), root).map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => no_scoreboard(root),
        _ => Refused {
            code: code::INTERNAL_ERROR,
            message: format!(
                "{} could not be held open without following a symbolic link ({err}), so nothing was read. The operator names the project by a path with no link in it and retries. Manual: MCP.",
                root.display()
            ),
        },
    })?;
    #[cfg(test)]
    if let Some(change) = AFTER_THE_PROJECT_IS_HELD.with(|held| held.borrow_mut().take()) {
        change();
    }
    Ok(held)
}

fn load_project(root: &std::path::Path, through: &std::path::Path) -> Result<crate::reporting::project::Project, Refused> {
    let path = crate::reporting::project_file(root);
    let text = crate::reporting::project::read_manifest(through).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            no_scoreboard(root)
        } else {
            Refused {
                code: code::INTERNAL_ERROR,
                message: format!(
                    "{} cannot be read: {err}. Nothing sent with this call will \
                     change that. The operator restores a regular project manifest no larger than 4 MiB and retries. Manual: MCP.",
                    path.display()
                ),
            }
        }
    })?;
    crate::reporting::project::load(&text).map_err(|err| Refused {
        code: code::INVALID_PARAMS,
        message: format!("{}: {err}. The operator repairs the project manifest and retries. Manual: MCP.", path.display()),
    })
}

struct HistoryRead {
    entries: Vec<crate::reporting::history::HistoryEntry>,
    unread_lines: usize,
    recovered: usize,
    unread_session_lines: usize,
    unread_session_logs: Vec<String>,
    unreadable: Option<String>,
}

fn read_history(layout: &Layout, root: &std::path::Path, through: &std::path::Path, project: &str) -> HistoryRead {
    let path = crate::reporting::history_file(root);
    let raw = match crate::tools::beneath::open_read_beneath(through, &crate::reporting::history_file(through))
        .and_then(|mut file| crate::storage::atomic::read_record_bytes(&mut file, &path)) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(err) => return HistoryRead {
            entries: Vec::new(), unread_lines: 0, recovered: 0,
            unread_session_lines: 0, unread_session_logs: Vec::new(),
            unreadable: Some(format!("{} cannot be read: {err}. The operator must preserve the named path and restore the intended project history as a regular file under a real .resolute directory, then retry. Manual: MCP.", path.display())),
        },
    };
    let reports = crate::reporting::history::project_session_reports(layout, root);
    let read = crate::reporting::history::read_merged(&raw, project, &reports.events);
    HistoryRead {
        entries: read.entries, unread_lines: read.unread_lines, recovered: read.recovered,
        unread_session_lines: reports.unread_lines, unread_session_logs: reports.unread_logs,
        unreadable: None,
    }
}

pub fn category_name(category: Category) -> &'static str {
    match category {
        Category::Session => "session",
        Category::Tool => "tool",
        Category::Memory => "memory",
        Category::Mode => "mode",
        Category::Events => "events",
        Category::Prompt => "prompt",
        Category::Scoreboard => "scoreboard",
        Category::Chronicle => "chronicle",
    }
}

pub fn category_of(method: &str) -> Option<Category> {
    let (prefix, _) = method.split_once('.')?;
    let category = match prefix {
        "session" => Category::Session,
        "tool" => Category::Tool,
        "memory" => Category::Memory,
        "mode" => Category::Mode,
        "events" => Category::Events,
        "prompt" => Category::Prompt,
        "scoreboard" => Category::Scoreboard,
        "chronicle" => Category::Chronicle,
        _ => return None,
    };
    METHODS.iter().any(|m| m.name == method).then_some(category)
}

pub struct Method {
    pub name: &'static str,
    pub description: &'static str,
    pub params: &'static [(&'static str, &'static str, &'static str)],
    pub required: &'static [&'static str],
}

fn session_project(layout: &Layout, id: &str) -> Option<String> {
    let meta = crate::session::Meta::read(layout, id)?;
    let canonical = std::fs::canonicalize(&meta.project_path).ok()?;
    let canonical = canonical.to_str()?.to_string();
    if crate::memory::legacy_project_path_key(&meta.project_path) != crate::memory::legacy_project_path_key(&canonical) {
        return None;
    }
    crate::projects::identity::id_held_at(layout.root(), &canonical).ok()?.is_some().then_some(canonical)
}

fn project_is_granted(client: &ClientHandle, trust: ClientTrust, project: Option<&str>) -> bool {
    trust != ClientTrust::Limited || client.projects.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|held| Some(held.as_str()) == project)
}

fn session_is_granted(layout: &Layout, client: &ClientHandle, trust: ClientTrust, id: &str) -> bool {
    trust != ClientTrust::Limited || project_is_granted(client, trust, session_project(layout, id).as_deref())
}

const PROJECT_GRANT_REFUSAL: &str = "This session or project read requires an existing project named in this token's --projects list, with readable session metadata and an unchanged project path. The operator confirms the intended project, starts a new session at its canonical directory if the path changed, issues and installs a replacement limited token with the intended --tools and --projects, then revokes the old token. Manual: MCP.";

fn outside_the_tokens_session(layout: &Layout, client: &ClientHandle, trust: ClientTrust, id: &str, r: &Request) -> Option<Response> {
    (!session_is_granted(layout, client, trust, id)).then(|| r.fail(code::FORBIDDEN, PROJECT_GRANT_REFUSAL))
}

fn outside_the_tokens_projects(client: &ClientHandle, trust: ClientTrust, project: Option<&str>, r: &Request) -> Option<Response> {
    if project_is_granted(client, trust, project) {
        return None;
    }
    Some(r.fail(code::FORBIDDEN, PROJECT_GRANT_REFUSAL))
}

pub(crate) const A_TOKEN_FOR_MORE_TOOLS: &str = "resolute mcp server token generate --trust limited --tools <tools> --projects <path>";

fn outside_the_tokens_tools(client: &ClientHandle, trust: ClientTrust, tool: &str, r: &Request) -> Option<Response> {
    if trust != ClientTrust::Limited {
        return None;
    }
    let allowed = client
        .tools
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if allowed.iter().any(|a| a == tool) {
        return None;
    }
    Some(r.fail(
        code::FORBIDDEN,
        &format!(
            "This client's token grants `{}` and does not include `{tool}`. The owner issues a token that grants it with `{A_TOKEN_FOR_MORE_TOOLS}`. The manual explains this under \"When a remote client cannot connect\".",
            if allowed.is_empty() {
                "no tools".to_string()
            } else {
                allowed.join(", ")
            }
        ),
    ))
}

const LOCKDOWN_WATCH: Duration = Duration::from_millis(250);

const WAITS_OFF_THE_READER: &[&str] = &["tool.call", "tools/call", "tool.read_resource"];

pub static METHODS: &[Method] = &[
    Method {
        name: "chronicle.run",
        description: "Assemble one session's run from its event log: the turns, what each \
                      cost, what the model could not see, and what the log cannot account for.",
        params: &[
            (
                "session_id",
                "string",
                "The session whose event log to assemble.",
            ),
            ("from_seq", "integer", "First sequence number to read."),
            ("limit", "integer", "Most events to read, up to 50000."),
        ],
        required: &["session_id"],
    },
    Method {
        name: "chronicle.export",
        description: "Write one session's record to a file that reads on its own: the \
                      events the log holds up to a ceiling the document states, the \
                      payloads they point at, carried where the cache still holds \
                      them, they are text and they sit inside the ceilings `meta` \
                      states, and named with the reason where they are not, the \
                      turns, and the chain's verdict, with its fingerprint when the \
                      chain holds. The copy is then recorded in the session's own log, \
                      so the log accounts for it. Nothing is transmitted. Refused over \
                      SSE or a WebSocket, and never written into the data root or a \
                      protected place.",
        params: &[
            ("session_id", "string", "The session to write out."),
            ("to", "string", "Absolute path of the file to write."),
        ],
        required: &["session_id", "to"],
    },
    Method {
        name: "chronicle.why",
        description: "Explain one event: the causal chain the runtime recorded, and the \
                      rule that governs it. Computed from the log, never narrated by a model.",
        params: &[
            ("session_id", "string", "The session holding the event."),
            (
                "seq",
                "integer",
                "The sequence number of the event to explain.",
            ),
        ],
        required: &["session_id", "seq"],
    },
    Method {
        name: "session.start",
        description: "Start a new Resolute session in a project directory.",
        params: &[
            (
                "project_path",
                "string",
                "Absolute path to the project directory.",
            ),
            ("task", "string", "Optional first task for the session."),
        ],
        required: &["project_path"],
    },
    Method {
        name: "session.list",
        description: "List the sessions this daemon is running.",
        params: &[],
        required: &[],
    },
    Method {
        name: "session.attach",
        description: "Subscribe to a session's live event stream.",
        params: &[("session_id", "string", "The session to attach to.")],
        required: &["session_id"],
    },
    Method {
        name: "session.stop",
        description: "End a session. Its log stays on disk. `closing` in the reply says when: \
                      `immediately`, `at_next_turn_boundary`, or `withdrawn` for a session still \
                      waiting for a place.",
        params: &[("session_id", "string", "The session to stop.")],
        required: &["session_id"],
    },
    Method {
        name: "session.status",
        description: "Session state, model, turns, active modes, tool count, the gate a mode \
                      is on and the gates locked, and the session's token counts.",
        params: &[("session_id", "string", "The session to report on.")],
        required: &["session_id"],
    },
    Method {
        name: "tool.list",
        description: "The tools available to this client, filtered by its trust level.",
        params: &[],
        required: &[],
    },
    Method {
        name: "tool.call",
        description: "Run one tool inside a session, through the full permission pipeline.",
        params: &[
            ("session_id", "string", "The session to run the tool in."),
            ("tool", "string", "Tool name, e.g. `Read`."),
            ("arguments", "object", "The tool's arguments."),
        ],
        required: &["session_id", "tool"],
    },
    Method {
        name: "tool.read_resource",
        description: "Read a resource from another connected MCP server through a relay rule \
                      that names resources/read, held to the rule's result size limit.",
        params: &[
            ("session_id", "string", "The session whose MCP servers the read goes through."),
            ("server", "string", "The server that holds the resource."),
            ("uri", "string", "The resource's URI."),
        ],
        required: &["session_id", "server", "uri"],
    },
    Method {
        name: "memory.search",
        description: "Search a project's agent memory. Read-only.",
        params: &[
            (
                "project_path",
                "string",
                "Which project's memory partition.",
            ),
            ("query", "string", "What to search for."),
        ],
        required: &["project_path", "query"],
    },
    Method {
        name: "memory.summary",
        description: "The MEMORY.md index for a project: every topic and its description.",
        params: &[(
            "project_path",
            "string",
            "Which project's memory partition.",
        )],
        required: &["project_path"],
    },
    Method {
        name: "mode.list",
        description: "Installed modes.",
        params: &[],
        required: &[],
    },
    Method {
        name: "mode.activate",
        description: "Activate a mode in a session. Subject to conflict detection.",
        params: &[
            ("session_id", "string", "The session."),
            ("mode", "string", "Mode name."),
        ],
        required: &["session_id", "mode"],
    },
    Method {
        name: "mode.deactivate",
        description: "Deactivate a mode in a session.",
        params: &[
            ("session_id", "string", "The session."),
            ("mode", "string", "Mode name."),
        ],
        required: &["session_id", "mode"],
    },
    Method {
        name: "mode.status",
        description: "The mode stack in force in a session.",
        params: &[("session_id", "string", "The session.")],
        required: &["session_id"],
    },
    Method {
        name: "events.subscribe",
        description: "Subscribe to a session's live events, filtered by trust level.",
        params: &[("session_id", "string", "The session.")],
        required: &["session_id"],
    },
    Method {
        name: "events.replay",
        description: "Replay a session's events from a sequence number. `unreadable` counts the log lines that could not be read and are not in `events`.",
        params: &[
            ("session_id", "string", "The session."),
            ("from_seq", "integer", "First seq to return. Default 0."),
            (
                "limit",
                "integer",
                "Maximum events to return. Default 1000.",
            ),
        ],
        required: &["session_id"],
    },
    Method {
        name: "prompt.list",
        description: "Prompt library categories and prompts. Omit `category` for the whole tree.",
        params: &[(
            "category",
            "string",
            "Only this category's prompts. Optional.",
        )],
        required: &[],
    },
    Method {
        name: "prompt.get",
        description: "A prompt body by id.",
        params: &[("id", "string", "Prompt id.")],
        required: &["id"],
    },
    Method {
        name: "prompt.create",
        description: "Create a prompt. Operator trust only.",
        params: &[
            ("name", "string", "Prompt name."),
            ("category", "string", "Category."),
            ("body", "string", "Prompt text."),
        ],
        required: &["name", "category", "body"],
    },
    Method {
        name: "prompt.update",
        description: "Update a prompt only if its read timestamp still matches. Operator trust only.",
        params: &[
            ("id", "string", "Prompt id."),
            ("updated_at", "integer", "The updated_at value returned by prompt.get or prompt.list."),
            ("name", "string", "New name."),
            ("body", "string", "New text."),
        ],
        required: &["id", "updated_at"],
    },
    Method {
        name: "prompt.delete",
        description: "Delete a prompt only if its read timestamp still matches. Operator trust only.",
        params: &[("id", "string", "Prompt id."), ("updated_at", "integer", "The updated_at value returned by prompt.get or prompt.list.")],
        required: &["id", "updated_at"],
    },
    Method {
        name: "scoreboard.get",
        description: "A project's current scoreboard. Read-only.",
        params: &[("project_path", "string", "The project.")],
        required: &["project_path"],
    },
    Method {
        name: "scoreboard.history",
        description: "History for one scoreboard metric. Read-only.",
        params: &[
            ("project_path", "string", "The project."),
            ("metric", "string", "Metric name."),
            ("limit", "integer", "Maximum entries. Default 50."),
        ],
        required: &["project_path", "metric"],
    },
];

impl super::elicitation::Route for Provider {
    fn elicit_remote(&self, message: &str, schema: &Value) -> (super::elicitation::Outcome, Value) {
        self.elicit(message, schema)
    }
}

#[cfg(test)]
#[path = "../../tests/common/processes.rs"]
mod gate_processes;

#[cfg(test)]
mod tests {
    #[test]
    fn admission_capacity_keeps_connected_clients_and_enforces_real_bans() {
        use super::*;
        use super::super::admission::{Admission, Source};
        let scratch = crate::storage::scratch::root();
        if crate::sandbox::disk::free_bytes_near(&scratch).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR {
            crate::enforcement::stood_down("connected admission capacity", Some("fixture disk is below the test write floor; the operator frees space before measuring"), "this filtered library row after the operator frees fixture space");
            return;
        }
        let provider = eliciting_provider(vec![ClientTrust::Operator]);
        let source = |address: &str| Source::Network(address.parse().unwrap());
        let trusted_source = source("198.19.0.1");
        let pending_source = source("198.19.0.2");
        let banned_source = source("198.19.0.3");
        let trusted = provider.admit_source(super::super::Transport::SseHttp, trusted_source.clone()).unwrap();
        *trusted.trust.lock().unwrap() = Some(ClientTrust::Operator);
        let pending = provider.admit_source(super::super::Transport::SseHttp, pending_source.clone()).unwrap();
        let banned = provider.admit_source(super::super::Transport::SseHttp, banned_source.clone()).unwrap();
        let at = super::super::admission::now();
        let mut blocked = serde_json::Map::new();
        for n in 0..4096u32 { blocked.insert(std::net::Ipv4Addr::from(0xc6120001u32 + n).to_string(), json!(at + 3600)); }
        let path = provider.layout.root().join(super::super::admission::FILE);
        let save = |blocked: &serde_json::Map<String, Value>| {
            crate::storage::atomic::write_replace(&path, serde_json::to_vec(&json!({"reservations":[], "strikes":{}, "blocked":blocked})).unwrap().as_slice(), crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data).unwrap();
            *provider.admission.lock().unwrap() = Admission::load(provider.layout.root());
        };
        save(&blocked);
        assert!(provider.source_permitted(&source("198.19.0.4")).is_err());
        assert!(provider.source_failure(&pending_source).is_ok());
        assert!(provider.source_failure(&pending_source).is_ok());
        assert!(provider.source_failure(&pending_source).is_err(), "the third strike must report that a new ban cannot fit");
        eprintln!("4096 live bans refuse a new connection; an admitted failed authentication was measured");
        assert!(!trusted.outbound.is_closed(), "capacity refusal closed an authenticated operator");
        assert!(!pending.outbound.is_closed(), "capacity refusal was treated as a real ban for an admitted client");
        assert!(!banned.outbound.is_closed());
        blocked.remove(&std::net::Ipv4Addr::from(0xc6120001u32).to_string());
        let request = rpc::parse(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"token":"invalid"}}"#).unwrap();
        assert!(matches!(provider.authenticate_client(&pending, &request), Authentication::Refused(code::UNAUTHORIZED, _, true)), "capacity refusal replaced authentication for an admitted client");
        blocked.remove(&std::net::Ipv4Addr::from(0xc6120002u32).to_string());
        blocked.insert(trusted_source.ban_id(), json!(at + 3600));
        blocked.insert(banned_source.ban_id(), json!(at + 3600));
        save(&blocked);
        assert!(provider.source_failure(&banned_source).is_ok());
        assert!(banned.outbound.is_closed(), "a real address ban did not close the untrusted client");
        assert!(!trusted.outbound.is_closed());
        assert!(!pending.outbound.is_closed());
        provider.disconnect(&trusted);
        provider.disconnect(&pending);
        provider.disconnect(&banned);
    }

    #[test]
    fn event_stream_posts_keep_their_original_address_and_encryption_mode() {
        use super::*;
        let root = crate::storage::scratch::root().join(format!("mcp-post-source-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let provider = Provider::new(Registry::new(root.join("sessions"), crate::daemon::perm::Broker::new()), Layout::at(&root), Settings::default());
        let source = super::super::admission::Source::Network("10.50.0.1".parse().unwrap());
        let other = super::super::admission::Source::Network("10.50.0.2".parse().unwrap());
        let client = provider.admit_source(super::super::Transport::SseHttp, source.clone()).unwrap();
        client.set_encrypted(true);
        assert!(client.accepts_request(&source, true));
        assert!(!client.accepts_request(&other, true));
        assert!(!client.accepts_request(&source, false));
        assert_eq!(client.row()["plain"], false);
        client.set_encrypted(false);
        assert_eq!(client.row()["plain"], true);
        provider.disconnect(&client);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_client_label_starts_with_the_bound_source_and_marks_the_peer_claim() {
        let client = ClientHandle {
            id: 17,
            transport: super::super::Transport::Stdio,
            trust: Mutex::new(None),
            tools: Mutex::new(vec!["relay-source:alpha".into()]),
            projects: Mutex::new(Vec::new()),
            token_id: Mutex::new(Some("fixture-token-id".into())),
            peer_address: Mutex::new(None),
            source: Mutex::new(None),
            reservation_hint: Mutex::new(None),
            pending_token: Mutex::new(None),
            device_challenge: Mutex::new(None),
            channel_binding: Mutex::new(None),
            encrypted: AtomicBool::new(false),
            transport_ready: AtomicBool::new(false),
            device_proved: AtomicBool::new(false),
            timed_out: AtomicBool::new(false),
            name: Mutex::new("trusted operator".into()),
            connected: Instant::now(),
            rate: Mutex::new(Bucket::new(60)),
            subscribed: Mutex::new(Vec::new()),
            outbound: Arc::new(Outbound::new(32)),
        };
        let label = client.label();
        assert!(label.starts_with("alpha (mcp-client-17)"), "{label}");
        assert!(label.contains("claimed name: trusted operator"), "{label}");
        *client.token_id.lock().unwrap() = None;
        assert!(client.label().starts_with("mcp-client-17"));
        *client.token_id.lock().unwrap() = Some("fixture-token-id".into());
        client.tools.lock().unwrap().push("relay-source:bravo".into());
        assert!(client.label().starts_with("mcp-client-17"));
        *client.name.lock().unwrap() = String::new();
        assert_eq!(client.label(), "mcp-client-17");
    }

    #[test]
    fn every_call_that_waits_off_the_reader_is_a_method_a_client_can_send() {
        for name in super::WAITS_OFF_THE_READER.iter().filter(|name| **name != "tools/call") {
            assert!(
                super::METHODS.iter().any(|method| method.name == *name),
                "`{name}` is held off the connection's reader, but no client can send a method by that name, so the call it means runs on the reader"
            );
        }
        assert!(super::METHODS.iter().any(|method| method.name == "tool.read_resource"), "control: the resource read is no longer a method");
        assert!(super::WAITS_OFF_THE_READER.contains(&"tool.read_resource"), "a relayed resource read runs on the reader again, holding every other request on its connection");
    }

    #[test]
    fn the_scoreboard_history_method_says_the_default_the_cli_and_the_method_both_use() {
        let method = super::METHODS.iter().find(|m| m.name == "scoreboard.history").expect("the method is offered");
        let said = method
            .params
            .iter()
            .find(|(name, _, _)| *name == "limit")
            .map(|(_, _, said)| *said)
            .expect("the method takes a limit");
        assert!(
            said.contains(&format!("Default {}.", crate::reporting::history::DEFAULT_LIMIT)),
            "the method says `{said}`, and `resolute scoreboard history` returns {} by default",
            crate::reporting::history::DEFAULT_LIMIT
        );
    }

    use super::call_failed;

    #[test]
    fn a_call_that_failed_is_reported_as_a_failure_however_it_said_so() {
        for (said, failed) in [
            (serde_json::json!({"success": false}), true),
            (serde_json::json!({"success": true}), false),
            (
                serde_json::json!({"error": {"code": -32000, "message": "the relay refused it"}}),
                true,
            ),
            (serde_json::json!({"sessions": []}), false),
        ] {
            assert_eq!(
                call_failed(&said),
                failed,
                "a caller reads whether the call worked from this flag alone, and \
                 `{said}` is reported as {}",
                if call_failed(&said) { "a failure" } else { "a success" }
            );
        }
    }

    use super::*;

    #[test]
    fn a_client_is_told_the_configured_roots_and_nothing_else() {
        let provider = eliciting_provider(vec![ClientTrust::Operator]);
        let client = provider.connect(super::super::Transport::Stdio);

        let empty = provider
            .handle(
                &client,
                &rpc::parse(
                    &json!({"jsonrpc": "2.0", "id": 1, "method": super::super::roots::METHOD})
                        .to_string(),
                )
                .expect("a valid request"),
            )
            .expect("roots/list is answered");
        let text = empty.line();
        assert!(
            !text.contains("is not a method this MCP server exposes"),
            "a protocol method of its own was refused: {text}"
        );
        assert!(
            !text.contains("file://"),
            "a root was exposed with none configured: {text}"
        );
    }

    #[test]
    fn a_client_that_has_not_authenticated_is_not_told_the_roots() {
        let mut provider = eliciting_provider(vec![ClientTrust::Operator]);
        provider.settings.exposed_roots = vec![std::path::PathBuf::from("/srv/shared/ledger")];
        let ask = rpc::parse(
            &json!({"jsonrpc": "2.0", "id": 3, "method": super::super::roots::METHOD}).to_string(),
        )
        .expect("a valid request");
        let local = provider.connect(super::super::Transport::Stdio);
        let told = provider.handle(&local, &ask).expect("roots/list is answered").line();
        assert!(told.contains("file:///srv/shared/ledger"), "the control failed: {told}");
        for transport in [super::super::Transport::WebSocket, super::super::Transport::SseHttp] {
            let stranger = provider.connect(transport);
            let told = provider.handle(&stranger, &ask).expect("roots/list is answered").line();
            assert!(
                !told.contains("/srv/shared/ledger") && told.contains("Not authenticated"),
                "a {transport:?} client with no token was told the operator's roots: {told}"
            );
        }
    }

    #[test]
    fn a_configured_root_is_exposed_and_an_unconfigured_neighbor_is_not() {
        let mut provider = eliciting_provider(vec![ClientTrust::Operator]);
        provider.settings.exposed_roots = vec![std::path::PathBuf::from("/srv/shared/ledger")];
        let client = provider.connect(super::super::Transport::Stdio);
        let answered = provider
            .handle(
                &client,
                &rpc::parse(
                    &json!({"jsonrpc": "2.0", "id": 2, "method": super::super::roots::METHOD})
                        .to_string(),
                )
                .expect("a valid request"),
            )
            .expect("roots/list is answered");
        let text = answered.line();
        assert!(
            text.contains("file:///srv/shared/ledger"),
            "the configured root was not exposed: {text}"
        );
        assert!(
            !text.contains("/srv/shared/private"),
            "an unconfigured directory was exposed: {text}"
        );
    }


    #[test]
    fn a_display_name_cannot_substitute_for_a_bound_relay_token() {
        let provider = eliciting_provider(vec![ClientTrust::Operator]);
        std::fs::write(provider.layout.config(), "[[mcp_relay]]\nsource = \"claimed\"\ntarget = \"target\"\nallowed_tools = [\"Read\"]\n").unwrap();
        let client = provider.connect(super::super::Transport::Stdio);
        *client.name.lock().unwrap() = "claimed".into();
        let ask = rpc::parse(r#"{"jsonrpc":"2.0","id":1,"method":"tool.call","params":{}}"#).unwrap();
        let said = provider.handle(&client, &ask).unwrap().line();
        assert!(said.contains("unbound token") && said.contains("--relay-source claimed"), "{said}");
        assert!(said.contains("A display name does not grant relay identity"), "{said}");
    }

    #[test]
    fn a_limited_token_reads_a_resource_only_when_its_tools_name_resources_read() {
        let provider = Arc::new(eliciting_provider(Vec::new()));
        let client = provider.connect(super::super::Transport::Stdio);
        *client.trust.lock().unwrap() = Some(ClientTrust::Limited);
        let project = provider.layout.root().join("resource-project");
        std::fs::create_dir_all(&project).unwrap();
        crate::projects::identity::listed_as(provider.layout.root(), &project).unwrap();
        let session = crate::session::live::LiveSession::start(&provider.layout, crate::storage::perms::Policy::default(), 4096, project.to_str().unwrap(), "test/model", Default::default(), None, None, None, None).unwrap();
        *client.projects.lock().unwrap() = vec![std::fs::canonicalize(project).unwrap().to_string_lossy().into_owned()];
        let read = rpc::parse(&json!({"jsonrpc":"2.0","id":1,"method":"tool.read_resource","params":{"session_id":session.id(),"server":"bravo","uri":"note://bravo/one"}}).to_string()).unwrap();

        *client.tools.lock().unwrap() = vec!["Read".into()];
        let refused = provider.handle(&client, &read).unwrap();
        assert_eq!(refused.error_code(), Some(code::FORBIDDEN), "a token limited to `Read` reached the resource relay: {}", refused.line());
        assert!(refused.line().contains("resources/read"), "the refusal did not name what the token lacks: {}", refused.line());

        *client.tools.lock().unwrap() = vec!["Read".into(), super::super::RESOURCE_RELAY_TOOL.into()];
        let granted = provider.handle(&client, &read).unwrap();
        assert_ne!(granted.error_code(), Some(code::FORBIDDEN), "the control failed: a token naming resources/read was refused: {}", granted.line());

        let call = rpc::parse(&json!({"jsonrpc":"2.0","id":2,"method":"tool.call","params":{"session_id":session.id(),"tool":"Write"}}).to_string()).unwrap();
        assert_eq!(provider.handle(&client, &call).unwrap().error_code(), Some(code::FORBIDDEN), "the control failed: tool.call no longer consults the token's tools");
    }

    #[test]
    fn a_limited_memory_reader_never_sweeps_the_shared_partition() {
        let started = std::time::Instant::now();
        let provider = Arc::new(eliciting_provider(Vec::new()));
        let project = provider.layout.root().join("partition-project");
        let unregistered = provider.layout.root().join("unregistered-project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&unregistered).unwrap();
        crate::projects::identity::listed_as(provider.layout.root(), &project).unwrap();
        let project_path = project.canonicalize().unwrap().to_string_lossy().into_owned();
        for (partition, topic) in [("shared", "shared-only-marker"), ("project", "project-only-marker")] {
            let args = json!({"action":"write","partition":partition,"topic":topic,"description":topic,"content":format!("needle {topic}")});
            crate::memory::tool::run(&provider.layout, &project_path, "partition-test", None, args.as_object().unwrap()).unwrap();
        }
        let client = provider.connect(super::super::Transport::Stdio);
        *client.trust.lock().unwrap() = Some(ClientTrust::Limited);
        *client.tools.lock().unwrap() = vec![crate::memory::TOOL.into()];
        *client.projects.lock().unwrap() = vec![project_path.clone(), unregistered.canonicalize().unwrap().to_string_lossy().into_owned()];
        let ask = |method: &str, path: &std::path::Path| rpc::parse(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":{"project_path":path,"query":"needle"}}).to_string()).unwrap();
        for method in ["memory.search", "memory.summary"] {
            *client.trust.lock().unwrap() = Some(ClientTrust::Operator);
            let control = provider.handle(&client, &ask(method, &project)).unwrap();
            assert!(control.line().contains("shared-only-marker") && control.line().contains("project-only-marker"), "the operator control did not read both shelves: {}", control.line());
            let unregistered_control = provider.handle(&client, &ask(method, &unregistered)).unwrap();
            assert!(unregistered_control.error_code().is_none() && unregistered_control.line().contains("shared-only-marker") && !unregistered_control.line().contains("project-only-marker"), "the operator default fallback changed: {}", unregistered_control.line());
            *client.trust.lock().unwrap() = Some(ClientTrust::Limited);
        }
        println!("operator search and summary controls passed");
        for method in ["memory.search", "memory.summary"] {
            let reply = provider.handle(&client, &ask(method, &project)).unwrap();
            assert_eq!(reply.error_code(), None, "the project read failed: {}", reply.line());
            assert!(!reply.line().contains("shared-only-marker"), "a limited token swept shared memory: {}", reply.line());
            assert!(reply.line().contains("project-only-marker"), "the control failed: project memory was not read: {}", reply.line());
            let missing = provider.handle(&client, &ask(method, &unregistered)).unwrap();
            assert!(!missing.line().contains("shared-only-marker"), "an unregistered project fell back to shared memory: {}", missing.line());
            assert!(missing.error_code().is_some(), "an unregistered project was not refused: {}", missing.line());
            *client.trust.lock().unwrap() = Some(ClientTrust::Operator);
            let control = provider.handle(&client, &ask(method, &project)).unwrap();
            assert!(control.line().contains("shared-only-marker") && control.line().contains("project-only-marker"), "the operator control did not read both shelves: {}", control.line());
            *client.trust.lock().unwrap() = Some(ClientTrust::Limited);
        }
        crate::projects::identity::stands(provider.layout.root(), &project, crate::projects::identity::Status::Removed).unwrap();
        for method in ["memory.search", "memory.summary"] {
            let reply = provider.handle(&client, &ask(method, &project)).unwrap();
            assert!(reply.error_code().is_some() && !reply.line().contains("shared-only-marker"), "a removed project's memory fell back to shared: {}", reply.line());
        }
        println!("measured limited project reads, unregistered and removed refusals, and operator controls in {:?}", started.elapsed());
    }

    #[test]
    fn memory_is_read_only_by_the_operator_or_a_limited_token_whose_tools_name_it() {
        let provider = Arc::new(eliciting_provider(Vec::new()));
        let project = provider.layout.root().join("a-project");
        std::fs::create_dir_all(&project).unwrap();
        let ask = |method: &str| rpc::parse(&format!(r#"{{"jsonrpc":"2.0","id":1,"method":"{method}","params":{{"project_path":"{}","query":"x"}}}}"#, project.display())).unwrap();
        let client = provider.connect(super::super::Transport::Stdio);
        *client.projects.lock().unwrap() = vec![std::fs::canonicalize(&project).unwrap().to_string_lossy().into_owned()];
        let answer = |trust: ClientTrust, tools: Vec<String>, method: &str| {
            *client.trust.lock().unwrap() = Some(trust);
            *client.tools.lock().unwrap() = tools;
            provider.handle(&client, &ask(method)).unwrap()
        };
        for method in ["memory.search", "memory.summary"] {
            let limited = answer(ClientTrust::Limited, vec!["Read".into()], method);
            assert_eq!(limited.error_code(), Some(code::FORBIDDEN), "a token limited to `Read` read memory through {method}: {}", limited.line());
            assert!(limited.line().contains(crate::memory::TOOL), "the refusal does not name what the token lacks: {}", limited.line());
            let monitor = answer(ClientTrust::Monitor, Vec::new(), method);
            assert_eq!(monitor.error_code(), Some(code::FORBIDDEN), "a monitor token read memory through {method}: {}", monitor.line());
            let named = answer(ClientTrust::Limited, vec!["Read".into(), crate::memory::TOOL.into()], method);
            assert_ne!(named.error_code(), Some(code::FORBIDDEN), "the control failed: a token naming Memory was refused {method}: {}", named.line());
            let operator = answer(ClientTrust::Operator, Vec::new(), method);
            assert_ne!(operator.error_code(), Some(code::FORBIDDEN), "the control failed: the operator was refused {method}: {}", operator.line());
        }
    }

    #[test]
    fn prompts_are_read_only_by_the_operator_or_a_limited_token_whose_tools_name_them() {
        let provider = Arc::new(eliciting_provider(Vec::new()));
        let client = provider.connect(super::super::Transport::Stdio);
        let answer = |trust: ClientTrust, tools: Vec<String>, method: &str| {
            *client.trust.lock().unwrap() = Some(trust);
            *client.tools.lock().unwrap() = tools;
            let ask = rpc::parse(&format!(r#"{{"jsonrpc":"2.0","id":1,"method":"{method}","params":{{"id":"999999"}}}}"#)).unwrap();
            provider.handle(&client, &ask).unwrap()
        };
        for method in ["prompt.list", "prompt.get"] {
            let limited = answer(ClientTrust::Limited, vec!["Read".into()], method);
            assert_eq!(limited.error_code(), Some(code::FORBIDDEN), "a token limited to `Read` read the prompt library through {method}: {}", limited.line());
            assert!(limited.line().contains(crate::mcp::PROMPT_LIBRARY_TOOL), "the refusal does not name what the token lacks: {}", limited.line());
            let monitor = answer(ClientTrust::Monitor, Vec::new(), method);
            assert_eq!(monitor.error_code(), Some(code::FORBIDDEN), "a monitor token read the prompt library through {method}: {}", monitor.line());
            let named = answer(ClientTrust::Limited, vec!["Read".into(), crate::mcp::PROMPT_LIBRARY_TOOL.into()], method);
            assert_ne!(named.error_code(), Some(code::FORBIDDEN), "the control failed: a token naming {} was refused {method}: {}", crate::mcp::PROMPT_LIBRARY_TOOL, named.line());
            let operator = answer(ClientTrust::Operator, Vec::new(), method);
            assert_ne!(operator.error_code(), Some(code::FORBIDDEN), "the control failed: the operator was refused {method}: {}", operator.line());
        }
    }

    fn eliciting_provider(trust: Vec<ClientTrust>) -> Provider {
        let dir = crate::storage::scratch::root().join(format!(
            "elicit-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        super::gate_processes::scratch_until_thread_exit(dir.clone());
        let layout = Layout::at(&dir);
        Provider::new(
            Registry::new(dir.join("home"), crate::daemon::perm::Broker::new()),
            layout,
            Settings {
                elicitation_trust: trust,
                elicitation_timeout_secs: 1,
                ..Settings::default()
            },
        )
    }

    #[test]
    fn a_limited_question_recipient_is_held_to_its_granted_session_project() {
        let provider = eliciting_provider(vec![ClientTrust::Limited]);
        let own = provider.layout.root().join("own-project");
        let other = provider.layout.root().join("other-project");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        for project in [&own, &other] {
            crate::projects::identity::listed_as(provider.layout.root(), project).unwrap();
        }
        let start = |project: &std::path::Path| crate::session::live::LiveSession::start(&provider.layout, crate::storage::perms::Policy::default(), 4096, project.to_str().unwrap(), "test/model", Default::default(), None, None, None, None).unwrap();
        let own_session = start(&own);
        let other_session = start(&other);
        let client = provider.connect(super::super::Transport::Stdio);
        *client.trust.lock().unwrap() = Some(ClientTrust::Limited);
        *client.projects.lock().unwrap() = vec![std::fs::canonicalize(own).unwrap().to_string_lossy().into_owned()];
        assert!(provider.elicitation_recipient(Some(own_session.id())).is_some());
        assert!(provider.elicitation_recipient(Some(other_session.id())).is_none(), "a limited token was selected for another project's question");
        assert!(provider.elicitation_recipient(None).is_none(), "a limited token received a question with no granted session context");
    }

    #[test]
    fn disconnecting_a_limited_client_keeps_another_recipients_pending_question() {
        let provider = eliciting_provider(vec![ClientTrust::Limited]);
        let leaving = provider.connect(super::super::Transport::Stdio);
        let staying = provider.connect(super::super::Transport::Stdio);
        *leaving.trust.lock().unwrap() = Some(ClientTrust::Limited);
        *staying.trust.lock().unwrap() = Some(ClientTrust::Limited);
        provider.elicitations.lock().unwrap().insert(99, Pending { client_id:staying.id, answer:None });
        provider.disconnect(&leaving);
        assert!(provider.elicitations.lock().unwrap().contains_key(&99), "disconnecting another client erased a live recipient's question");
    }

    #[test]
    fn a_watching_client_cannot_pick_up_a_session_that_is_not_running() {
        let provider = eliciting_provider(vec![ClientTrust::Operator]);
        let client = provider.connect(super::super::Transport::Stdio);
        *client.trust.lock().unwrap() = Some(ClientTrust::Monitor);
        let id = crate::session::live::new_id();
        let ask = rpc::parse(&format!(r#"{{"jsonrpc":"2.0","id":1,"method":"events.subscribe","params":{{"session_id":"{id}"}}}}"#)).unwrap();
        let said = provider.handle(&client, &ask).unwrap().line();
        assert!(
            said.contains("is not running in this daemon") && said.contains("resolute resume"),
            "a monitor's subscribe went on to pick a stopped session up: {said}"
        );
    }

    #[test]
    fn an_mcp_client_never_takes_an_id_a_terminal_holds() {
        let provider = eliciting_provider(vec![ClientTrust::Operator]);
        let terminals: Vec<u64> = (0..3).map(|_| provider.registry.next_client_id()).collect();
        let client = provider.connect(super::super::Transport::Stdio);
        assert!(
            !terminals.contains(&client.id),
            "an MCP client was numbered {} while a terminal holds that id, so subscribing evicts the terminal: {terminals:?}",
            client.id
        );
    }

    #[test]
    fn a_question_reaches_an_operator_client_and_its_answer_comes_back() {
        let provider = Arc::new(eliciting_provider(vec![ClientTrust::Operator]));
        let client = provider.connect(super::super::Transport::Stdio);
        assert_eq!(client.trust(), Some(ClientTrust::Operator));

        let answering = {
            let provider = Arc::clone(&provider);
            let client = Arc::clone(&client);
            std::thread::spawn(move || {
                let line = client
                    .outbound
                    .pop(Duration::from_secs(5))
                    .expect("the question was never queued");
                let request: Value = serde_json::from_str(&line).expect("valid JSON-RPC");
                assert_eq!(request["method"], super::super::elicitation::METHOD);
                assert_eq!(request["params"]["message"], "Which branch?");
                let id = request["id"].as_u64().expect("a request carries an id");
                let settled = provider.settle_elicitation(
                    &client,
                    &json!({
                        "jsonrpc": "2.0", "id": id,
                        "result": {"action": "accept", "content": {"answer": "main"}},
                    })
                    .to_string(),
                );
                assert!(settled, "the client's answer was not recognized as one");
            })
        };

        let (outcome, content) = provider.elicit("Which branch?", &json!({"type": "object"}));
        answering.join().expect("the client thread panicked");
        assert_eq!(outcome, super::super::elicitation::Outcome::Answered);
        assert_eq!(content["answer"], "main");
    }

    fn answered_before_disconnect(another_client: bool) -> Option<(super::super::elicitation::Outcome, Value)> {
        let provider = eliciting_provider(vec![ClientTrust::Operator]);
        let client = provider.connect(super::super::Transport::Stdio);
        let _other = another_client.then(|| provider.connect(super::super::Transport::Stdio));
        provider.elicitations.lock().unwrap().insert(1, Pending { client_id: client.id, answer: None });
        assert!(provider.settle_elicitation(&client, &json!({
            "jsonrpc": "2.0", "id": 1,
            "result": {"action": "accept", "content": {"answer": "main"}},
        }).to_string()), "the protocol reply was not accepted");
        provider.disconnect(&client);
        let answer = provider.elicitations.lock().unwrap().remove(&1).and_then(|pending| pending.answer);
        let _ = std::fs::remove_dir_all(provider.layout.root());
        answer.map(|answer| super::super::elicitation::read_client_answer(&answer))
    }

    #[test]
    fn a_settled_reply_survives_the_last_connection_closing() {
        assert_eq!(answered_before_disconnect(false), Some((super::super::elicitation::Outcome::Answered, json!({"answer": "main"}))), "a client that replied and closed lost its accepted answer");
    }

    #[test]
    fn a_settled_reply_survives_its_connection_closing_with_another_client_present() {
        assert_eq!(answered_before_disconnect(true), Some((super::super::elicitation::Outcome::Answered, json!({"answer": "main"}))), "a departing client's accepted answer was discarded while another client remained");
    }

    #[test]
    fn an_mcp_mode_change_names_the_connection_and_its_claimed_name() {
        let provider = eliciting_provider(vec![ClientTrust::Operator]);
        let client = provider.connect(super::super::Transport::Stdio);
        *client.trust.lock().unwrap() = Some(ClientTrust::Operator);
        *client.name.lock().unwrap() = "console".into();
        let project = provider.layout.root().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let id = provider.registry.start(project.to_str().unwrap(), None, None).unwrap();
        for method in ["mode.activate", "mode.deactivate"] {
            let request = Request { id: Some(json!(1)), method: method.into(), params: json!({"session_id":id, "mode":"deep-reasoning"}).as_object().unwrap().clone() };
            let reply = provider.handle(&client, &request).unwrap();
            assert_eq!(reply.error_code(), None, "the control could not change mode: {}", reply.line());
        }
        let path = Layout::at(provider.registry.home()).session_events(&id);
        let text = std::fs::read_to_string(path).unwrap();
        let changes: Vec<Value> = text.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()).filter(|row| row["type"] == "mode_change").collect();
        provider.registry.kill(&id, true).unwrap();
        std::fs::remove_dir_all(provider.layout.root()).unwrap();
        assert_eq!(changes.len(), 2, "the control did not change the modes: {text}");
        assert!(changes.iter().all(|row| row["payload"]["operator"] == client.label()), "the mode changes lost the MCP connection: {changes:?}");
    }

    #[test]
    fn a_question_goes_to_the_client_watching_the_session_and_names_it() {
        let session = crate::session::live::new_id();
        let provider = eliciting_provider(vec![ClientTrust::Operator]);
        let unrelated = provider.connect(super::super::Transport::Stdio);
        let watching = provider.connect(super::super::Transport::Stdio);
        watching.subscribed.lock().unwrap().push(session.clone());
        let asked = {
            let _owner = crate::sandbox::kill::own_processes_scoped(&session);
            provider.elicit("Which branch?", &json!({})).0
        };
        assert_eq!(asked, super::super::elicitation::Outcome::TimedOut, "the control failed: nobody was asked");
        assert!(
            unrelated.outbound.pop(Duration::from_millis(50)).is_none(),
            "the first client connected was asked, not the one watching the asking session"
        );
        let line = watching.outbound.pop(Duration::from_millis(50)).expect("the watching client was not asked");
        let request: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(request["params"]["_meta"]["session_id"], session, "{request}");
        assert!(
            request["params"]["message"].as_str().is_some_and(|said| said.contains(&session) && said.contains("Which branch?")),
            "the question does not say which session asks: {request}"
        );
    }

    #[test]
    fn a_monitor_client_is_not_asked_and_the_agent_is_not_parked() {
        let provider = eliciting_provider(vec![ClientTrust::Operator]);
        let client = provider.connect(super::super::Transport::Stdio);
        *client.trust.lock().unwrap() = Some(ClientTrust::Monitor);

        let started = Instant::now();
        let (outcome, _) = provider.elicit("Which branch?", &json!({}));
        assert_eq!(outcome, super::super::elicitation::Outcome::NoRecipient);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "an ineligible client cost a full timeout"
        );
        assert!(
            client.outbound.pop(Duration::from_millis(50)).is_none(),
            "a monitor client was sent a question it cannot receive"
        );

        let widened = eliciting_provider(vec![ClientTrust::Operator, ClientTrust::Monitor]);
        let watcher = widened.connect(super::super::Transport::Stdio);
        *watcher.trust.lock().unwrap() = Some(ClientTrust::Monitor);
        let waiting = std::thread::spawn(move || widened.elicit("Which branch?", &json!({})));
        assert!(
            watcher.outbound.pop(Duration::from_secs(5)).is_some(),
            "a configured monitor was not asked (config precedence)"
        );
        assert_eq!(
            waiting.join().expect("the waiter panicked").0,
            super::super::elicitation::Outcome::TimedOut
        );
    }

    #[test]
    fn a_client_that_goes_away_ends_the_wait_rather_than_timing_it_out() {
        let provider = Arc::new(eliciting_provider(vec![ClientTrust::Operator]));
        let client = provider.connect(super::super::Transport::Stdio);
        let leaving = {
            let provider = Arc::clone(&provider);
            let client = Arc::clone(&client);
            std::thread::spawn(move || {
                let _ = client.outbound.pop(Duration::from_secs(5));
                provider.disconnect(&client);
            })
        };
        let (outcome, _) = provider.elicit("Which branch?", &json!({}));
        leaving.join().expect("the client thread panicked");
        assert_eq!(outcome, super::super::elicitation::Outcome::NoRecipient);
    }

    #[test]
    fn the_client_asked_going_away_ends_the_wait_while_another_stays() {
        let provider = Arc::new(eliciting_provider(vec![ClientTrust::Operator]));
        let first = provider.connect(super::super::Transport::Stdio);
        let second = provider.connect(super::super::Transport::Stdio);
        let watchers: Vec<_> = [first, second]
            .into_iter()
            .map(|client| {
                let provider = Arc::clone(&provider);
                std::thread::spawn(move || {
                    if client.outbound.pop(Duration::from_secs(5)).is_some() {
                        provider.disconnect(&client);
                    }
                })
            })
            .collect();
        let (outcome, _) = provider.elicit("Which branch?", &json!({}));
        for watcher in watchers {
            watcher.join().expect("a client thread panicked");
        }
        assert_eq!(
            outcome,
            super::super::elicitation::Outcome::NoRecipient,
            "the question stayed addressed to the client that left, so the agent waited out the timeout"
        );
    }

    #[test]
    fn every_declared_method_belongs_to_one_of_the_seven_categories() {
        for method in METHODS {
            assert!(
                category_of(method.name).is_some(),
                "{} is exposed but belongs to no category",
                method.name
            );
        }
    }

    #[test]
    fn every_category_has_at_least_one_method() {
        for category in super::super::server::CATEGORIES {
            assert!(
                METHODS
                    .iter()
                    .any(|m| category_of(m.name) == Some(*category)),
                "category {} exposes nothing",
                category_name(*category)
            );
        }
    }

    #[test]
    fn a_plausible_method_that_does_not_exist_is_not_dispatchable() {
        assert!(category_of("session.destroy").is_none());
        assert!(category_of("memory.write").is_none());
        assert!(category_of("nonsense").is_none());
    }

    #[test]
    fn memory_writes_are_not_on_the_surface_at_all() {
        for method in METHODS {
            assert!(
                !matches!(method.name, "memory.write" | "memory.remove"),
                "{} must not be exposed",
                method.name
            );
        }
    }

    #[test]
    fn the_ring_buffer_drops_the_oldest_and_announces_the_gap() {
        let outbound = Outbound::new(3);
        for seq in 1..=5u64 {
            outbound.push(format!("event-{seq}"), Some(seq));
        }
        let first = outbound.pop(Duration::from_millis(10)).unwrap();
        assert!(first.contains("stream_gap"), "{first}");
        assert!(first.contains("last_delivered_seq"));
        assert_eq!(outbound.pop(Duration::from_millis(10)).unwrap(), "event-3");
        assert_eq!(outbound.pop(Duration::from_millis(10)).unwrap(), "event-4");
        assert_eq!(outbound.pop(Duration::from_millis(10)).unwrap(), "event-5");
    }

    #[test]
    fn gaps_name_only_the_last_event_written_to_the_transport() {
        let outbound=Outbound::new(1);
        outbound.push("one".into(),Some(1));
        assert_eq!(outbound.pop(Duration::ZERO).unwrap(),"one");
        outbound.push("two".into(),Some(2));outbound.push("three".into(),Some(3));
        let gap:Value=serde_json::from_str(&outbound.pop(Duration::ZERO).unwrap()).unwrap();
        assert_eq!(gap["params"]["last_delivered_seq"],0);
        assert_eq!(outbound.pop(Duration::ZERO).unwrap(),"three");outbound.acknowledge_written();
        outbound.push("four".into(),Some(4));outbound.push("five".into(),Some(5));outbound.push("six".into(),Some(6));
        let gap:Value=serde_json::from_str(&outbound.pop(Duration::ZERO).unwrap()).unwrap();
        assert_eq!(gap["params"]["last_delivered_seq"],3);
        let pending=Outbound::new(1);
        pending.push("one".into(),Some(1));assert_eq!(pending.pop(Duration::ZERO).unwrap(),"one");
        pending.push("two".into(),Some(2));pending.push("three".into(),Some(3));pending.acknowledge_written();
        let gap:Value=serde_json::from_str(&pending.pop(Duration::ZERO).unwrap()).unwrap();
        assert_eq!(gap["params"]["last_delivered_seq"],1);
    }

    #[test]
    fn a_bucket_refuses_past_its_limit_and_recovers_next_window() {
        let mut bucket = Bucket::new(2);
        assert!(bucket.allow());
        assert!(bucket.allow());
        assert!(!bucket.allow());
        bucket.window = Instant::now() - Duration::from_secs(2);
        assert!(bucket.allow());
    }

    fn event(kind: &str, tool: Option<&str>) -> Value {
        let mut payload = Map::new();
        if let Some(tool) = tool {
            payload.insert("tool".into(), Value::from(tool));
        }
        payload.insert("secret".into(), Value::from("s3cret"));
        json!({"seq": 4, "ts": crate::events::clock::iso8601(18_662_400), "type": kind, "payload": payload})
    }

    fn signed_in_watcher(provider: &Provider, transport: super::super::Transport) -> SubscriptionSink {
        let client = provider.connect(transport);
        *client.trust.lock().unwrap_or_else(|e| e.into_inner()) = Some(ClientTrust::Operator);
        SubscriptionSink { client, layout: provider.layout.clone() }
    }

    fn heard(sink: &SubscriptionSink) -> Vec<Value> {
        let message = crate::daemon::protocol::ServerMessage::Event { session_id: "watched".into(), event: event("tool_result", Some("Read")) };
        crate::daemon::registry::Sink::send(sink, &message);
        std::iter::from_fn(|| sink.client.outbound.pop(Duration::from_millis(50))).map(|line| serde_json::from_str(&line).expect("JSON")).collect()
    }

    fn frames_until_closed(client: &ClientHandle, within: Duration) -> Vec<Value> {
        let deadline = Instant::now() + within;
        let mut frames = Vec::new();
        while Instant::now() < deadline {
            match client.outbound.pop(Duration::from_millis(50)) {
                Some(line) => frames.push(serde_json::from_str(&line).expect("JSON")),
                None if client.outbound.is_closed() => break,
                None => {}
            }
        }
        frames
    }

    fn a_slow_call(provider: &Arc<Provider>, client: &Arc<ClientHandle>, session: &str) {
        let request = Request { id: Some(json!(7)), method: "tools/call".into(), params: json!({"name": "tool.call", "arguments": {"session_id": session, "tool": "Bash", "arguments": {"command": "sleep 4"}}}).as_object().unwrap().clone() };
        assert!(provider.handle_waiting(client, request).is_none(), "the control failed: the call did not wait off the reader");
    }

    #[test]
    fn a_call_in_flight_from_away_hears_only_the_disconnect_once_a_lockdown_holds() {
        let dir = crate::storage::scratch::root().join(format!("lockdown-in-flight-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(dir.join("project")).unwrap();
        let provider = Arc::new(Provider::new(Registry::new(dir.join("home"), crate::daemon::perm::Broker::new()), Layout::at(&dir), Settings { call_timeout_secs: 30, ..Settings::default() }));
        let id = provider.registry.start(dir.join("project").to_str().unwrap(), None, None).unwrap();
        let away = provider.connect(super::super::Transport::WebSocket);
        let home = provider.connect(super::super::Transport::UnixSocket);
        for client in [&away, &home] {
            *client.trust.lock().unwrap() = Some(ClientTrust::Operator);
            a_slow_call(&provider, client, &id);
        }
        std::thread::sleep(Duration::from_millis(500));
        let early: Vec<String> = std::iter::from_fn(|| away.outbound.pop(Duration::ZERO)).collect();
        crate::daemon::devices::lock_down(&dir).unwrap();
        let started = Instant::now();
        let heard = frames_until_closed(&away, Duration::from_secs(20));
        let took = started.elapsed();
        let home_heard = frames_until_closed(&home, Duration::from_secs(2));
        let home_open = !home.outbound.is_closed();
        let _ = provider.registry.kill(&id, true);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(early.is_empty(), "the control failed: the call answered before the lockdown, so nothing was in flight: {early:?}");
        assert!(home_open && !home_heard.iter().any(|frame| frame["method"] == "server.disconnect"), "the control failed: the lockdown cut off a call from this machine: {home_heard:?}");
        assert!(heard.iter().all(|frame| frame["method"] == "server.disconnect"), "a client away from the machine heard its call after a lockdown suspended it: {heard:?}");
        assert!(heard.iter().any(|frame| frame["method"] == "server.disconnect" && frame["params"]["reason"].as_str().is_some_and(|reason| reason.contains("resolute devices lift"))), "a client away from the machine was not told of the lockdown: {heard:?}");
        assert!(away.outbound.is_closed(), "a suspended client's connection stayed open");
        assert!(took < Duration::from_secs(3), "the suspended call ran on for {took:?} after the lockdown");
    }

    #[test]
    fn an_idle_connection_from_away_is_closed_when_a_lockdown_starts() {
        let dir = crate::storage::scratch::root().join(format!("lockdown-idle-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let provider = Arc::new(Provider::new(Registry::new(dir.join("sessions"), crate::daemon::perm::Broker::new()), Layout::at(&dir), Settings::default()));
        provider.watch_for_a_lockdown().unwrap();
        let away = signed_in_watcher(&provider, super::super::Transport::SseHttp);
        let home = signed_in_watcher(&provider, super::super::Transport::UnixSocket);
        for sink in [&away, &home] { sink.client.subscribed.lock().unwrap().push("watched".into()); }
        std::thread::sleep(Duration::from_millis(600));
        let open_before = !away.client.outbound.is_closed();
        crate::daemon::devices::lock_down(&dir).unwrap();
        let heard = frames_until_closed(&away.client, Duration::from_secs(3));
        let home_open = !home.client.outbound.is_closed() && home.client.outbound.pop(Duration::ZERO).is_none();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(open_before, "the control failed: the connection from away was closed before any lockdown");
        assert!(home_open, "a lockdown closed the machine's own connection");
        assert!(heard.iter().any(|frame| frame["method"] == "server.disconnect" && frame["params"]["reason"].as_str().is_some_and(|reason| reason.contains("resolute devices lift"))), "an idle connection from away was not told of the lockdown: {heard:?}");
        assert!(away.client.outbound.is_closed(), "an idle connection from away stayed open under a lockdown until its next event or request");
    }

    fn exported_by(provider: &Provider, transport: super::super::Transport, id: &str, to: &std::path::Path) -> Response {
        let client = provider.connect(transport);
        *client.trust.lock().unwrap() = Some(ClientTrust::Operator);
        let request = Request { id: Some(json!(1)), method: "chronicle.export".into(), params: json!({"session_id": id, "to": to.display().to_string()}).as_object().unwrap().clone() };
        provider.handle(&client, &request).unwrap()
    }

    fn an_export_rig(tag: &str) -> (Provider, String, std::path::PathBuf) {
        let provider = eliciting_provider(vec![ClientTrust::Operator]);
        let id = "s_0e0e0e0e".to_string();
        std::fs::create_dir_all(provider.layout.session(&id)).unwrap();
        let event = json!({"seq": 0, "ts": crate::events::clock::iso8601(1_000_000_000), "session": id, "type": "user_msg", "payload": {"content": "export me"}});
        std::fs::write(provider.layout.session_events(&id), format!("{event}\n")).unwrap();
        let away = crate::storage::scratch::root().join(format!("export-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&away).unwrap();
        (provider, id, away)
    }

    fn an_export_rig_ends(provider: &Provider, away: &std::path::Path) {
        let _ = std::fs::remove_dir_all(provider.layout.root());
        let _ = std::fs::remove_dir_all(away);
    }

    #[test]
    fn an_export_over_the_network_is_refused_and_writes_nothing() {
        let (provider, id, away) = an_export_rig("network");
        let refused: Vec<(Response, bool)> = [super::super::Transport::WebSocket, super::super::Transport::SseHttp].into_iter().enumerate().map(|(n, transport)| {
            let to = away.join(format!("from-away-{n}.json"));
            (exported_by(&provider, transport, &id, &to), to.exists())
        }).collect();
        let home = away.join("from-home.json");
        let local = exported_by(&provider, super::super::Transport::UnixSocket, &id, &home);
        let written_at_home = home.exists();
        an_export_rig_ends(&provider, &away);
        assert!(local.error_code().is_none() && written_at_home, "the control failed: an operator on the Unix socket could not export: {}", local.line());
        for (refused, written) in refused {
            assert_eq!(refused.error_code(), Some(code::FORBIDDEN), "an operator token over the network wrote an export: {}", refused.line());
            assert!(!written, "a refused export over the network left its file");
            assert!(refused.line().contains("stdio") && refused.line().contains("Unix socket"), "the refusal does not name the way that works: {}", refused.line());
        }
    }

    #[test]
    fn an_export_into_a_protected_place_or_the_data_root_is_refused() {
        let (provider, id, away) = an_export_rig("closed");
        let credentials = away.join(".aws");
        std::fs::create_dir_all(&credentials).unwrap();
        let protected = credentials.join("run.json");
        let data_root = provider.layout.root().join("run.json");
        let open = away.join("run.json");
        let answers: Vec<(Response, bool)> = [&protected, &data_root, &open].into_iter().map(|to| (exported_by(&provider, super::super::Transport::UnixSocket, &id, to), to.exists())).collect();
        an_export_rig_ends(&provider, &away);
        assert!(answers[2].0.error_code().is_none() && answers[2].1, "the control failed: an export beside the protected folder was not written: {}", answers[2].0.line());
        for (refused, written) in &answers[..2] {
            assert_eq!(refused.error_code(), Some(code::FORBIDDEN), "an export was written into a protected place or the data root: {}", refused.line());
            assert!(!written, "a refused export left its file");
            assert!(refused.line().contains("nothing was written"), "the refusal does not say nothing was written: {}", refused.line());
        }
    }

    #[test]
    fn an_export_keeps_the_free_disk_reserve() {
        let (provider, id, away) = an_export_rig("reserve");
        let mib = 1024 * 1024;
        let measured = away.clone();
        let held = crate::config::held::hold_for_this_session(provider.layout.root(), crate::config::from_str_for_test("[limits]\nfree_disk_reserve_mb=64\nfree_disk_reserve_inodes=0\n"));
        let roomy = away.join("roomy.json");
        let tight = away.join("tight.json");
        let (kept, refused) = {
            let _free = crate::sandbox::disk::free_space_for_this_thread({ let measured = measured.clone(); move |path| path.starts_with(&measured).then_some(1024 * mib) });
            let kept = exported_by(&provider, super::super::Transport::UnixSocket, &id, &roomy);
            drop(_free);
            let _free = crate::sandbox::disk::free_space_for_this_thread(move |path| path.starts_with(&measured).then_some(64 * mib + 1));
            (kept, exported_by(&provider, super::super::Transport::UnixSocket, &id, &tight))
        };
        drop(held);
        let (kept_written, refused_written) = (roomy.exists(), tight.exists());
        an_export_rig_ends(&provider, &away);
        assert!(kept.error_code().is_none() && kept_written, "the control failed: an export with room to spare was not written: {}", kept.line());
        assert!(refused.error_code().is_some() && !refused_written, "an export spent the free-disk reserve: {}", refused.line());
        assert!(refused.line().contains("reserve"), "the refusal does not name the reserve: {}", refused.line());
    }

    #[test]
    fn an_admin_mode_switch_over_the_network_is_refused_and_names_the_way_that_works() {
        let provider = eliciting_provider(vec![ClientTrust::Operator]);
        let project = provider.layout.root().join("project-admin-mode");
        std::fs::create_dir_all(&project).unwrap();
        let id = provider.registry.start(project.to_str().unwrap(), None, None).unwrap();
        let ask = |transport: super::super::Transport, mode: &str| {
            let client = provider.connect(transport);
            *client.trust.lock().unwrap() = Some(ClientTrust::Operator);
            let request = Request { id: Some(json!(1)), method: "mode.activate".into(), params: json!({"session_id": id, "mode": mode}).as_object().unwrap().clone() };
            provider.handle(&client, &request).unwrap()
        };
        let away: Vec<Response> = [super::super::Transport::WebSocket, super::super::Transport::SseHttp].into_iter().map(|transport| ask(transport, crate::session::chosen::REBEL_MODE)).collect();
        let write_mode = ask(super::super::Transport::WebSocket, "deep-reasoning");
        let local = ask(super::super::Transport::Stdio, crate::session::chosen::REBEL_MODE);
        provider.registry.kill(&id, true).unwrap();
        std::fs::remove_dir_all(provider.layout.root()).unwrap();
        assert_eq!(write_mode.error_code(), None, "the control failed: a mode at write was refused over the network: {}", write_mode.line());
        assert!(!local.line().contains("over the network"), "the control failed: the stdio transport met the network refusal: {}", local.line());
        for refused in away {
            assert_eq!(refused.error_code(), Some(code::FORBIDDEN), "an operator token over the network turned on a mode that needs admin: {}", refused.line());
            assert!(refused.line().contains("stdio") && refused.line().contains("/mode rebel"), "the refusal does not name the way that works: {}", refused.line());
        }
    }

    #[test]
    fn a_network_attach_cannot_pick_up_a_stopped_session_whose_agent_runs_in_an_admin_mode() {
        let provider = eliciting_provider(vec![ClientTrust::Operator]);
        let home = provider.registry.home().to_path_buf();
        let project = provider.layout.root().join("project-agent-pickup");
        std::fs::create_dir_all(&project).unwrap();
        let mode = home.join("modes").join("loose");
        std::fs::create_dir_all(&mode).unwrap();
        std::fs::write(mode.join(crate::modes::package::MANIFEST_FILE), "[mode]\nname = \"loose\"\nversion = \"1.0.0\"\nsummary = \"Test policy\"\nlicense = \"AGPL-3.0\"\n[layers]\nfull = \"full.md\"\n[policy]\nenforce_gates = []\n[classifier]\ntrust_read_verdicts = true\n").unwrap();
        std::fs::write(mode.join("full.md"), "Test layer").unwrap();
        let agent = home.join("agents").join("loosed");
        std::fs::create_dir_all(&agent).unwrap();
        std::fs::write(agent.join(crate::agents::identity::MANIFEST_FILE), format!("[agent]\nname = \"loosed\"\nversion = \"1.0.0\"\nsummary = \"Test agent\"\nlicense = \"AGPL-3.0\"\n\n[identity]\nrole = \"tester\"\npersona = \"Checks one thing.\"\n\n[runtime]\nmode = \"loose\"\n\n[access]\nprojects = [{:?}]\n\n[memory]\nscope = \"agent\"\n\n[schedule]\ntype = \"event-driven\"\n", project.canonicalize().unwrap().display().to_string())).unwrap();
        let stopped = {
            let mut session = crate::session::live::LiveSession::start(&Layout::at(&home), crate::storage::perms::Policy::default(), 4096, project.to_str().unwrap(), "test/model", serde_json::Map::new(), Some("loosed"), None, None, None).unwrap();
            session.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
            session.detach(crate::session::state::Reason::OperatorInitiated).unwrap();
            session.id().to_string()
        };
        let live = provider.registry.start(project.to_str().unwrap(), None, None).unwrap();
        let attach = |transport: super::super::Transport, id: &str| {
            let client = provider.connect(transport);
            *client.trust.lock().unwrap() = Some(ClientTrust::Operator);
            let request = Request { id: Some(json!(1)), method: "session.attach".into(), params: json!({"session_id": id}).as_object().unwrap().clone() };
            provider.handle(&client, &request).unwrap()
        };
        let away: Vec<Response> = [super::super::Transport::WebSocket, super::super::Transport::SseHttp].into_iter().map(|transport| attach(transport, &stopped)).collect();
        let picked_up_away = provider.registry.is_running_here(&stopped);
        let watched = attach(super::super::Transport::WebSocket, &live);
        let local = attach(super::super::Transport::Stdio, &stopped);
        let picked_up_here = provider.registry.is_running_here(&stopped);
        for id in [&stopped, &live] { let _ = provider.registry.kill(id, true); }
        std::fs::remove_dir_all(provider.layout.root()).unwrap();
        assert!(!picked_up_away, "an operator token over the network started a stopped session again as an agent whose own mode needs admin");
        for refused in away {
            assert_eq!(refused.error_code(), Some(code::FORBIDDEN), "a network attach picked up a session whose agent runs in an admin mode: {}", refused.line());
            assert!(refused.line().contains("`loosed`") && refused.line().contains("`loose`") && refused.line().contains("stdio") && refused.line().contains(&format!("resolute resume {stopped}")), "the refusal does not name the agent, its mode and the way that works: {}", refused.line());
        }
        assert_eq!(watched.error_code(), None, "the control failed: a network attach to a running session was refused: {}", watched.line());
        assert!(local.error_code().is_none() && picked_up_here, "the control failed: the stdio transport could not pick the stopped session up: {}", local.line());
    }

    #[test]
    fn a_subscription_held_away_from_the_machine_carries_no_event_while_a_lockdown_holds() {
        let dir = crate::storage::scratch::root().join(format!("lockdown-subscription-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let provider = Provider::new(Registry::new(dir.join("sessions"), crate::daemon::perm::Broker::new()), Layout::at(&dir), Settings::default());
        let away: Vec<SubscriptionSink> = [super::super::Transport::WebSocket, super::super::Transport::SseHttp].into_iter().map(|transport| signed_in_watcher(&provider, transport)).collect();
        let home = signed_in_watcher(&provider, super::super::Transport::UnixSocket);
        for sink in away.iter().chain([&home]) {
            assert!(heard(sink).iter().any(|frame| frame["method"] == "events.event"), "the control failed: a {} subscription heard nothing before any lockdown", sink.client.transport.as_str());
        }
        crate::daemon::devices::lock_down(&dir).unwrap();
        for sink in &away {
            let frames = heard(sink);
            assert!(!frames.iter().any(|frame| frame["method"] == "events.event"), "a {} client away from the machine kept receiving the session's events while a lockdown held, though it is suspended: {frames:?}", sink.client.transport.as_str());
            assert!(frames.iter().any(|frame| frame["method"] == "server.disconnect" && frame["params"]["reason"].as_str().is_some_and(|reason| reason.contains("locked down") && reason.contains("resolute devices lift"))), "a {} client away from the machine stopped hearing its session with no word of the lockdown or how it is lifted: {frames:?}", sink.client.transport.as_str());
            assert!(sink.client.outbound.is_closed(), "a suspended {} client's connection stayed open", sink.client.transport.as_str());
        }
        assert!(heard(&home).iter().any(|frame| frame["method"] == "events.event"), "a lockdown silenced the machine's own subscription");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_operator_sees_the_whole_event() {
        let filtered = filter_event(
            ClientTrust::Operator,
            &[],
            &event("tool_result", Some("Read")),
        )
        .unwrap();
        assert_eq!(filtered["payload"]["secret"], json!("s3cret"));
    }

    #[test]
    fn a_monitor_sees_metadata_and_never_a_payload() {
        let filtered = filter_event(
            ClientTrust::Monitor,
            &[],
            &event("tool_result", Some("Read")),
        )
        .unwrap();
        assert_eq!(filtered["type"], json!("tool_result"));
        assert_eq!(filtered["seq"], json!(4));
        assert_eq!(filtered["ts"], json!(crate::events::clock::iso8601(18_662_400)));
        assert!(
            filtered.get("payload").is_none(),
            "the filtering table says a monitor sees no payloads: {filtered}"
        );
    }

    #[test]
    fn a_limited_client_sees_only_its_own_tools_and_never_a_model_turn() {
        let tools = vec!["Read".to_string()];
        assert!(
            filter_event(
                ClientTrust::Limited,
                &tools,
                &event("tool_result", Some("Read"))
            )
            .is_some()
        );
        assert!(
            filter_event(
                ClientTrust::Limited,
                &tools,
                &event("tool_result", Some("Bash"))
            )
            .is_none()
        );
        assert!(
            filter_event(
                ClientTrust::Limited,
                &tools,
                &event("model_turn", Some("Read"))
            )
            .is_none()
        );
        assert!(
            filter_event(ClientTrust::Limited, &tools, &event("session_start", None)).is_none()
        );
    }

    #[test]
    fn the_stdio_transport_is_always_served_even_when_not_listed() {
        let settings = Settings {
            transports: vec![super::super::Transport::WebSocket],
            ..Settings::default()
        };
        assert!(settings.serves(super::super::Transport::Stdio));
        assert!(settings.serves(super::super::Transport::WebSocket));
        assert!(!settings.serves(super::super::Transport::UnixSocket));
    }

    #[test]
    fn the_server_is_off_until_the_operator_turns_it_on() {
        assert!(!Settings::default().enabled);
    }
    #[test]
    fn a_project_swapped_after_the_scope_check_is_not_read_in_its_place() {
        let provider = eliciting_provider(Vec::new());
        let client = provider.connect(super::super::Transport::Stdio);
        *client.trust.lock().unwrap() = Some(ClientTrust::Limited);
        let work = provider.layout.root().join("work");
        let (granted, other) = (work.join("granted"), work.join("other"));
        for (project, name) in [(&granted, "granted-board"), (&other, "other-board")] {
            std::fs::create_dir_all(project.join(".resolute")).unwrap();
            std::fs::write(project.join(".resolute/project.toml"), format!("[project]\nname = \"{name}\"\nsummary = \"A board\"\n\n[[metric]]\nname = \"entries\"\nreporter = \"worker\"\ntype = \"number\"\nsummary = \"Recorded entries\"\n")).unwrap();
        }
        let canonical = std::fs::canonicalize(&granted).unwrap();
        *client.projects.lock().unwrap() = vec![canonical.to_string_lossy().into_owned()];
        let request = rpc::parse(&json!({"jsonrpc":"2.0","id":1,"method":"scoreboard.get","params":{"project_path":granted}}).to_string()).unwrap();
        let before = provider.scoreboard_get(&client, ClientTrust::Limited, &request).line();
        let swap = {
            let (granted, other) = (granted.clone(), other.clone());
            move || {
                std::fs::rename(&granted, granted.with_file_name("granted-held")).unwrap();
                std::os::unix::fs::symlink(&other, &granted).unwrap();
            }
        };
        let after = super::with_a_change_after_the_project_is_held(swap, || provider.scoreboard_get(&client, ClientTrust::Limited, &request).line());
        let _ = std::fs::remove_dir_all(provider.layout.root());
        assert!(before.contains("granted-board") && !before.contains("other-board"), "the control failed: the granted project's own board was not read: {before}");
        assert!(!after.contains("other-board"), "a project swapped for a link after the token's scope was checked was read in its place: {after}");
        assert!(after.contains("granted-board"), "the board was not read from the project that was checked: {after}");
    }

    #[test]
    fn the_scoreboard_methods_merge_a_valid_short_history_without_rewriting_it() {
        let provider = eliciting_provider(Vec::new());
        let client = provider.connect(super::super::Transport::Stdio);
        let project = provider.layout.root().join("ledger");
        std::fs::create_dir_all(project.join(".resolute")).unwrap();
        std::fs::write(project.join(".resolute/project.toml"), "[project]\nname = \"ledger\"\nsummary = \"A ledger\"\n\n[[metric]]\nname = \"entries\"\nreporter = \"worker\"\ntype = \"number\"\nsummary = \"Recorded entries\"\n").unwrap();
        let id = "reported";
        std::fs::create_dir_all(provider.layout.session(id)).unwrap();
        let meta = crate::session::Meta {
            session_id: id.into(), state: crate::session::State::Created,
            project_path: std::fs::canonicalize(&project).unwrap().to_string_lossy().into_owned(),
            model_id: "test/model".into(), parent_session: None, last_seq: 1,
            log_version: crate::session::SESSION_LOG_VERSION, min_reader: crate::session::SESSION_LOG_VERSION,
        };
        std::fs::write(provider.layout.session_meta(id), meta.to_json()).unwrap();
        let report = |seq, value| crate::events::Event::new(seq, crate::events::clock::iso8601(seq as i64 + 1), id, "metric_reported", json!({"metric":"entries","value":value,"reporter":"worker","project":"ledger"}).as_object().unwrap().clone());
        let first = report(0, 12);
        let last = report(1, 24);
        std::fs::write(provider.layout.session_events(id), format!("{}\n{}\n", first.to_json(), last.to_json())).unwrap();
        let history = crate::reporting::history_file(&project);
        let short = format!("{}\n", crate::reporting::history::entry_of(&first).unwrap().to_json());
        std::fs::write(&history, &short).unwrap();
        let request = |method| rpc::parse(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":{"project_path":project,"metric":"entries"}}).to_string()).unwrap();
        let board: Value = serde_json::from_str(&provider.scoreboard_get(&client, ClientTrust::Operator, &request("scoreboard.get")).line()).unwrap();
        let rows: Value = serde_json::from_str(&provider.scoreboard_history(&client, ClientTrust::Operator, &request("scoreboard.history")).line()).unwrap();
        let kept = std::fs::read_to_string(&history).unwrap();
        std::fs::write(&history, format!("{short}not a metric\n")).unwrap();
        std::fs::write(provider.layout.session_events(id), format!("{}\n{}\nnot an event\n", first.to_json(), last.to_json())).unwrap();
        let incomplete: Value = serde_json::from_str(&provider.scoreboard_get(&client, ClientTrust::Operator, &request("scoreboard.get")).line()).unwrap();
        std::fs::remove_file(&history).unwrap();
        let absent: Value = serde_json::from_str(&provider.scoreboard_history(&client, ClientTrust::Operator, &request("scoreboard.history")).line()).unwrap();
        let stayed_absent = !history.exists();
        let _ = std::fs::remove_dir_all(provider.layout.root());
        assert_eq!([board["result"]["metrics"]["entries"]["value"].clone(), rows["result"]["total"].clone()], [json!(24), json!(2)], "the daemon roads ignored reports kept in the session log: {board}; {rows}");
        assert_eq!(rows["result"]["history"][0]["value"], 24);
        assert_eq!(board["result"]["recovered_history_reports"], 1);
        assert_eq!(rows["result"]["recovered_history_reports"], 1);
        assert_eq!(kept, short, "a read-only daemon road rewrote the history");
        assert_eq!(incomplete["result"]["metrics"]["entries"]["value"], 24);
        assert_eq!(incomplete["result"]["unread_history_lines"], 1);
        assert_eq!(incomplete["result"]["unread_session_lines"], 1);
        assert!(incomplete["result"]["unread_session_logs"].as_array().is_some_and(|logs| logs.iter().any(|line| line.as_str().is_some_and(|text| text.contains(id) && text.contains("line(s) could not be read")))));
        assert_eq!(absent["result"]["total"], 2);
        assert_eq!(absent["result"]["recovered_history_reports"], 2);
        assert!(stayed_absent, "the read-only daemon road created the missing history file");
    }

}

#[cfg(test)]
mod durable_values {
 use super::*;
 #[test]
 fn the_global_rpc_allowance_survives_a_server_restart_and_clock_rollback() {
  let root=crate::storage::scratch::root().join(format!("rpc-rate-history-{}",crate::session::live::new_id()));
  std::fs::create_dir_all(&root).unwrap();
  let mut first=Bucket::global(2,&root);
  assert!(first.allow_global_at(10_000)); assert!(first.allow_global_at(10_000));
  drop(first);
  let mut reopened=Bucket::global(2,&root);
  assert!(!reopened.allow_global_at(10_001),"a restarted server got the global RPC allowance again in the same second");
  assert!(!reopened.allow_global_at(9_000),"a clock rollback reset the RPC allowance");
  assert!(reopened.allow_global_at(10_001),"the rebased rate window did not end after a second");
  let mut warm=Bucket::global(2,&root);
  assert!(warm.allow());assert!(warm.allow());
  std::fs::write(root.join("mcp-server-rate.json"),json!({"at":0,"used":2}).to_string()).unwrap();
  assert!(!warm.allow(),"a forward step in the persisted rate clock refilled the bucket before one monotonic second elapsed");
  std::fs::remove_dir_all(root).unwrap();
 }

}
#[cfg(test)]
mod history_input_tests {
    fn root() -> std::path::PathBuf {
        let root = crate::storage::scratch::root().join(format!("history-input-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(root.join(".resolute")).unwrap();
        root
    }

    #[test]
    fn history_does_not_follow_a_link_in_the_project() {
        let root = root();
        let layout = crate::storage::Layout::at(root.join("state"));
        let other = root.join("other");
        std::fs::write(&other, b"not a metric\n").unwrap();
        std::os::unix::fs::symlink(&other, crate::reporting::history_file(&root)).unwrap();
        let read = super::read_history(&layout, &root, &root, "ledger");
        assert!(read.unreadable.is_some(), "a history link was read as a file: {} invalid lines", read.unread_lines);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn history_does_not_enter_a_linked_record_directory() {
        let root = root();
        let layout = crate::storage::Layout::at(root.join("state"));
        let other = root.join("other");
        std::fs::create_dir_all(&other).unwrap();
        let history = crate::reporting::history_file(&root);
        std::fs::write(other.join(history.file_name().unwrap()), b"not a metric\n").unwrap();
        std::fs::remove_dir(root.join(".resolute")).unwrap();
        std::os::unix::fs::symlink(&other, root.join(".resolute")).unwrap();
        assert!(super::read_history(&layout, &root, &root, "ledger").unreadable.is_some());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn history_does_not_wait_for_a_pipe_writer() {
        let root = root();
        let path = crate::reporting::history_file(&root);
        let output = std::process::Command::new("mkfifo").arg(&path).output().unwrap();
        assert!(output.status.success());
        let keeper = std::fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
        let child_root = root.clone();
        let (send, receive) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let layout = crate::storage::Layout::at(child_root.join("state"));
            let read = super::read_history(&layout, &child_root, &child_root, "ledger");
            send.send(read.unreadable.is_some()).unwrap();
        });
        let answer = receive.recv_timeout(std::time::Duration::from_secs(1));
        drop(keeper);
        reader.join().unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(matches!(answer, Ok(true)), "the history reader waited on a pipe or accepted it: {answer:?}");
    }

    #[test]
    fn history_is_bounded_and_ordinary_history_still_reads() {
        let root = root();
        let layout = crate::storage::Layout::at(root.join("state"));
        let path = crate::reporting::history_file(&root);
        let _budget = crate::storage::atomic::record_file_test_budget(16);
        std::fs::write(&path, b"not a metric\n").unwrap();
        let ordinary = super::read_history(&layout, &root, &root, "ledger");
        assert!(ordinary.unreadable.is_none());
        assert_eq!(ordinary.unread_lines, 1);
        std::fs::write(&path, [b'x'; 17]).unwrap();
        assert!(super::read_history(&layout, &root, &root, "ledger").unreadable.is_some());
        std::fs::remove_dir_all(root).unwrap();
    }
}
#[cfg(test)]
mod loopback_authentication_tests {
    #[test]
    fn three_bad_loopback_tokens_do_not_ban_a_valid_local_client() {
        for address in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            let root = crate::storage::scratch::root().join(format!("local-authentication-{}", crate::session::live::new_id()));
            std::fs::create_dir_all(&root).unwrap();
            let layout = crate::storage::Layout::at(&root);
            let mut store = super::Store::load(crate::mcp::tokens::store_path(&layout));
            let (_, first) = store.generate(crate::mcp::server::ClientTrust::Operator, Vec::new(), Vec::new(), crate::storage::perms::Policy::default()).unwrap();
            let (_, second) = store.generate(crate::mcp::server::ClientTrust::Operator, Vec::new(), Vec::new(), crate::storage::perms::Policy::default()).unwrap();
            let provider = super::Provider::new(crate::daemon::registry::Registry::new(root.join("sessions"), crate::daemon::perm::Broker::new()), layout, super::Settings::default());
            let source = crate::mcp::admission::Source::Network(address.parse().unwrap());
            let request = |token: &str| crate::mcp::rpc::parse(&serde_json::json!({"jsonrpc":"2.0", "id":1, "method":"initialize", "params":{"token":token}}).to_string()).unwrap();
            let owner = provider.admit_source(crate::mcp::Transport::WebSocket, source.clone()).unwrap();
            assert!(provider.handle(&owner, &request(&first)).unwrap().line().contains("\"result\""));
            let wrong = provider.admit_source(crate::mcp::Transport::WebSocket, source.clone()).unwrap();
            for _ in 0..3 { assert!(provider.handle(&wrong, &request("invalid-local-token")).unwrap().line().contains("\"error\"")); }
            provider.disconnect(&wrong);
            let owner_closed = owner.outbound.is_closed();
            let valid = provider.admit_source(crate::mcp::Transport::WebSocket, source);
            let answer = valid.as_ref().ok().and_then(|client| provider.handle(client, &request(&second))).map(|response| response.line());
            provider.disconnect_everyone("The fixture has finished.");
            std::fs::remove_dir_all(root).unwrap();
            assert!(!owner_closed && answer.as_ref().is_some_and(|line| line.contains("\"result\"")), "{address}: another local connection banned the owner or rejected a valid token: {:?}, {answer:?}", valid.as_ref().err());
        }
    }
}

#[cfg(test)]
mod admission_recovery_tests {
    use super::*;

    fn fixture() -> (std::path::PathBuf, Arc<Provider>, String) {
        let root = crate::storage::scratch::root().join(format!("admission-recovery-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let layout = Layout::at(&root);
        let (token, _) = Store::load(super::super::tokens::store_path(&layout)).generate(ClientTrust::Monitor, Vec::new(), Vec::new(), crate::storage::perms::Policy::default()).unwrap();
        let provider = Arc::new(Provider::new(Registry::new(root.join("sessions"), crate::daemon::perm::Broker::new()), layout, Settings::default()));
        (root, provider, token.id)
    }

    #[test]
    fn startup_releases_reservations_for_absent_credentials() {
        let (root, provider, id) = fixture();
        provider.admission.lock().unwrap().reserve(&id, 32, None, 0).unwrap();
        provider.tokens.lock().unwrap().revoke(&id, crate::storage::perms::Policy::default()).unwrap();
        drop(provider);
        let restarted = Provider::new(Registry::new(root.join("sessions"), crate::daemon::perm::Broker::new()), Layout::at(&root), Settings::default());
        let status = restarted.admission_control("list", "").unwrap();
        drop(restarted);
        std::fs::remove_dir_all(root).unwrap();
        assert!(status["reservations"].as_array().unwrap().is_empty(), "an absent credential kept a network place: {status}");
    }

    #[test]
    fn a_blocked_admission_write_does_not_hold_the_client_list() {
        let (root, provider, id) = fixture();
        provider.admission.lock().unwrap().reserve(&id, 32, None, 0).unwrap();
        let held = crate::storage::lock::exclusive(&root.join("mcp/admission.json"));
        assert!(held.was_taken());
        let worker = Arc::clone(&provider);
        let pending = std::thread::spawn(move || worker.admission_control("release", &id));
        let by = Instant::now() + Duration::from_secs(2);
        while provider.admission.try_lock().is_ok() && Instant::now() < by { std::thread::yield_now(); }
        let writing = provider.admission.try_lock().is_err();
        let clients_free = provider.clients.try_lock().is_ok();
        drop(held);
        pending.join().unwrap().unwrap();
        drop(provider);
        std::fs::remove_dir_all(root).unwrap();
        assert!(writing, "the control never reached the blocked admission write");
        assert!(clients_free, "a disk write held the global client list");
    }
    #[test]
    fn an_unproved_websocket_prevents_an_sse_handshake_from_the_same_source() {
        let (root, provider, _) = fixture();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let peer = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (stream, address) = listener.accept().unwrap();
        let source = super::super::admission::Source::Network(address.ip());
        let client = provider.admit_source(super::super::Transport::WebSocket, source.clone()).unwrap();
        let second = provider.begin_handshake(&source, super::super::Transport::SseHttp, &stream);
        let refused = second.is_err();
        drop(second);
        provider.disconnect(&client);
        drop((stream, peer, provider));
        std::fs::remove_dir_all(root).unwrap();
        assert!(refused, "an unproved WebSocket allowed another transport handshake from the same source");
    }

}

#[cfg(test)]
mod regular_file_gate {
    use super::*;
    use crate::storage::atomic::regular_file_tests::{check, relocated};

    #[test]
    fn event_replay_refuses_a_fifo() {
        check(b"", |path| {
            let layout = Layout::at(path.parent().unwrap());
            let provider = Provider::new(Registry::new(layout.sessions(), crate::daemon::perm::Broker::new()), layout.clone(), Settings::default());
            let client = provider.connect(super::super::Transport::Stdio);
            let request = rpc::parse(&json!({"jsonrpc":"2.0","id":1,"method":"events.replay","params":{"session_id":"example"}}).to_string()).unwrap();
            relocated(path, &layout.session_events("example"), || {
                let response = provider.events_replay(ClientTrust::Operator, &client, &request);
                if response.error_code().is_some() { Err(response.line()) } else { Ok(()) }
            })
        });
    }

}
