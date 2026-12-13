use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use super::conn::Attachment;
use super::protocol::{ClientMessage, ServerMessage, encode};
use super::registry::{Registry, Sink};

pub const TOKEN_HEADER: &str = "X-Resolute-Token";
pub const LAUNCH_FIELD: &str = "launch";
pub const OUTBOX_LIMIT: usize = 2048;

pub const NOT_FROM_ITS_ADDRESS: &str = "This page's token was given to a page at another address, so it is not \
     accepted from this one. A page signs in again from where it is: open a new link with `resolute dashboard`, or \
     reload a paired device's page. The manual explains this under \"The web dashboard\".";

pub const NOT_AUTHORIZED: &str = "This browser is not signed in. The operator can open a launch link from `resolute dashboard`, or approve this browser's short code from a signed-in dashboard in Settings > Devices, then enter the user password. A launch link opens one page once within ten minutes of being printed.";

pub const NO_LINK_AT_ALL: &str = "Launch link: run `resolute dashboard` on the machine and \
     open the full address, including `#t=`.";

pub const LINK_IS_NOT_THIS_DAEMONS: &str = "That launch link is not one this daemon printed: \
     it was printed before the daemon last started, or it was cut short or changed when it was \
     copied, or it was used or lapsed so long ago that the daemon no longer remembers it. A \
     printed link opens one page once, within ten minutes of being printed. Run `resolute \
     dashboard` for a new address and open that.";

pub const LINK_ALREADY_USED: &str = "That launch link was already used. A printed link opens one \
     page, once: opening it again, reloading a page that still shows it, or opening it in another \
     tab, browser or address (such as the machine's Tailscale name instead of the printed \
     address) is refused. Run `resolute dashboard` for a new link and open it once, exactly as \
     printed.";

pub const LINK_LAPSED: &str = "That launch link lapsed: a printed link opens a page only within \
     ten minutes of being printed. Run `resolute dashboard` for a new link and open it within ten \
     minutes.";

pub fn link_pushed_out() -> String {
    format!("That launch link was pushed out by newer ones: this daemon keeps the {LAUNCH_LINKS_HELD} most recent links, and more were printed after it. Run `resolute dashboard` for a new link and open it.")
}

pub fn a_link_that_is_gone(why: &str) -> bool {
    why == LINK_ALREADY_USED || why == LINK_LAPSED || why == link_pushed_out()
}

pub const A_RENEWAL_WITHDRAWN: &str = "This page cannot renew itself: it said goodbye, was signed out, \
     was locked down or has already renewed once, so the link it kept to renew itself is withdrawn. \
     Run `resolute dashboard` for a new address and open that. While a lockdown holds, a page away from \
     home signs in only after it is lifted from home, so lift it there first.";

pub const A_RENEWAL_WITHDRAWN_BY_A_LOCKDOWN: &str = "The link this page kept to renew itself is withdrawn. \
     Once the lockdown is lifted from home, run `resolute dashboard` for a new address and open that.";

pub const NO_SURFACE: &str = "This daemon serves the dashboard and owns no sessions, \
     so there is nothing behind these routes to answer. Start the daemon with \
     `resolute daemon start`.";

struct Queue {
    lines: VecDeque<String>,
    closed: bool,
}

pub const A_PAGE_MINTS_NO_LAUNCH_LINK: &str = "The operator makes launch links on Linux with `resolute dashboard`. For a new browser or phone, approve its short code from a signed-in dashboard in Settings > Devices, then enter the user password.";

pub struct Outbox {
    queue: Mutex<Queue>,
    ready: Condvar,
    device: Mutex<Option<String>>,
    last_read: Mutex<Instant>,
    at_home: AtomicBool,
    used_away_from_home: AtomicBool,
    launch_admin: AtomicBool,
    peer: Mutex<Option<std::net::IpAddr>>,
    opened_at: Mutex<Option<String>>,
}

impl Default for Outbox {
    fn default() -> Self {
        Outbox {
            queue: Mutex::new(Queue {
                lines: VecDeque::new(),
                closed: false,
            }),
            ready: Condvar::new(),
            device: Mutex::new(None),
            last_read: Mutex::new(Instant::now()),
            at_home: AtomicBool::new(false),
            used_away_from_home: AtomicBool::new(false),
            peer: Mutex::new(None),
            opened_at: Mutex::new(None),
            launch_admin: AtomicBool::new(false),
        }
    }
}

impl Outbox {
    fn held_off_by_a_lockdown(&self, home: &std::path::Path) -> bool {
        (self.used_away_from_home.load(Ordering::SeqCst) || !self.at_home.load(Ordering::SeqCst)) && super::devices::locked_down(home)
    }

    pub fn belongs_to(&self, device: &str) {
        *self.device.lock().unwrap_or_else(|e| e.into_inner()) = Some(device.to_string());
    }

    pub fn is_at_home(&self, at_home: bool) {
        if !at_home {
            self.used_away_from_home.store(true, Ordering::SeqCst);
        }
        self.at_home.store(at_home, Ordering::SeqCst);
    }

    pub fn can_be_asked(&self, home: &std::path::Path) -> bool {
        let Some(device) = self.device() else {
            return false;
        };
        let open = !self.queue.lock().unwrap_or_else(|e| e.into_inner()).closed;
        let read_lately = self.last_read.lock().unwrap_or_else(|e| e.into_inner()).elapsed() < UNREACHED_GRACE;
        let not_suspended = (self.at_home.load(Ordering::SeqCst)
            && !self.used_away_from_home.load(Ordering::SeqCst)) || !super::devices::locked_down(home);
        let answers = super::devices::level_of(home, &device).is_some_and(|level| level >= super::levels::Level::Write);
        open && read_lately && not_suspended && answers
    }

    pub fn push(&self, line: String) {
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        if queue.closed {
            return;
        }
        if queue.lines.len() >= OUTBOX_LIMIT {
            queue.closed = true;
            queue.lines.clear();
            queue.lines.push_back(encode(
                &ServerMessage::Notice {
                    message: format!(
                        "This browser fell {OUTBOX_LIMIT} messages behind the session it \
                         is watching, so the daemon stopped queueing for it rather than \
                         grow without a bound. Reload to start reading again."
                    ),
                }
                .to_json(),
            ));
            self.ready.notify_all();
            return;
        }
        queue.lines.push_back(line);
        self.ready.notify_all();
    }

    pub fn take_line(&self, within: Duration) -> Option<String> {
        *self.last_read.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(line) = queue.lines.pop_front() {
                return Some(line);
            }
            if queue.closed {
                return None;
            }
            let (held, timed_out) = self
                .ready
                .wait_timeout(queue, within)
                .unwrap_or_else(|e| e.into_inner());
            queue = held;
            if timed_out.timed_out() && queue.lines.is_empty() {
                return Some(String::new());
            }
        }
    }

    pub fn close(&self) {
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        queue.closed = true;
        self.ready.notify_all();
    }
}

impl Sink for Outbox {
    fn send(&self, message: &ServerMessage) {
        self.push(encode(&message.to_json()));
    }

    fn device(&self) -> Option<String> {
        self.device.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn asks_a_person(&self) -> bool {
        true
    }

    fn is_a_page(&self) -> bool {
        true
    }

    fn reached_from(&self) -> Option<String> {
        Some(self.where_the_page_is())
    }
}

impl Outbox {
    pub fn where_the_page_is(&self) -> String {
        let peer = self.peer.lock().unwrap_or_else(|e| e.into_inner()).map(|address| address.to_canonical());
        let opened = self.opened_at.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let over_the_tailnet = peer.is_some_and(super::home_network::in_a_tailnet);
        let at = match opened.as_deref() {
            Some(host) if a_private_host(host) || (over_the_tailnet && a_tailnet_name(host)) => format!(", request addressed to {host} (a proxy may rewrite this address)"),
            Some(_) => ", opened at the address the operator chose".to_string(),
            None => String::new(),
        };
        match peer {
            Some(address) if address.is_loopback() => page_location_is_uncertain("reaching this machine over a local connection, possibly via a proxy from another machine", &at),
            Some(address) if super::home_network::in_a_tailnet(address) => format!("the dashboard in a web browser on a device reaching this machine over the tailnet{at}"),
            Some(_) if self.at_home.load(Ordering::SeqCst) => format!("the dashboard in a web browser on another machine on the home network{at}"),
            Some(_) => format!("the dashboard in a web browser away from home{at}"),
            None => page_location_is_uncertain("reached via a proxy, so from where is not known", &at),
        }
    }

    pub fn opened_at(&self, host: Option<&str>) {
        *self.opened_at.lock().unwrap_or_else(|e| e.into_inner()) = host.and_then(a_host_as_told);
    }
}

fn page_location_is_uncertain(connection: &str, at: &str) -> String {
    format!("the dashboard in a web browser {connection}{at}. If they are not at this machine, a file path or a localhost address here is not something they can open; when unsure, show what they need in the chat too")
}

const A_HOST_TOLD_IS_AT_MOST: usize = 260;

fn a_host_as_told(host: &str) -> Option<String> {
    if !a_host_can_be_told(host) { return None; }
    let name = super::dashboard::authority_name(host)?.to_ascii_lowercase();
    let written = match host.strip_prefix('[') {
        Some(rest) => rest.split_once(']').and_then(|(_, tail)| tail.strip_prefix(':')),
        None => host.rsplit_once(':').map(|(_, port)| port),
    };
    let port = match written { Some(port) => Some(port.parse::<u16>().ok()?), None => None };
    let name = if host.starts_with('[') { format!("[{name}]") } else { name };
    Some(port.map_or(name.clone(), |port| format!("{name}:{port}")))
}

fn a_host_can_be_told(host: &str) -> bool {
    if host.len() > A_HOST_TOLD_IS_AT_MOST || !host.is_ascii() {
        return false;
    }
    let Some(name) = super::dashboard::authority_name(host) else { return false };
    if let Some(port) = host.strip_prefix(name).and_then(|rest| rest.strip_prefix(':'))
        && !port.bytes().all(|byte| byte.is_ascii_digit())
    {
        return false;
    }
    if host.starts_with('[') {
        return host.split_once(']').is_some_and(|(_, tail)| tail.is_empty() || tail.strip_prefix(':').is_some_and(|port| port.bytes().all(|byte| byte.is_ascii_digit())));
    }
    name.trim_end_matches('.').split('.').all(|label| {
        !label.is_empty() && label.len() <= 63
            && label.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            && label.as_bytes().last().is_some_and(u8::is_ascii_alphanumeric)
            && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    })
}

fn a_tailnet_name(host: &str) -> bool {
    super::dashboard::authority_name(host).is_some_and(|name| name.trim_end_matches('.').to_ascii_lowercase().rsplit('.').take(2).eq(["net", "ts"]))
}

fn a_private_host(host: &str) -> bool {
    let Some(name) = super::dashboard::authority_name(host) else { return false };
    let name = name.trim_start_matches('[').trim_end_matches(']').trim_end_matches('.').to_ascii_lowercase();
    match name.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local() || super::home_network::in_a_tailnet(ip.into()),
        Ok(std::net::IpAddr::V6(ip)) => ip.is_loopback() || ip.is_unicast_link_local() || (ip.segments()[0] & 0xfe00) == 0xfc00 || super::home_network::in_a_tailnet(ip.into()),
        Err(_) => {
            let labels: Vec<&str> = name.rsplit('.').collect();
            labels.len() == 1 || matches!(labels.first(), Some(&("local" | "lan" | "internal"))) || labels.get(..2) == Some(&["arpa", "home"][..])
        }
    }
}

pub fn answers_the_caller(message: &ServerMessage) -> bool {
    matches!(
        message,
        ServerMessage::Reply { .. } | ServerMessage::Error { .. }
    )
}

pub struct BrowserSink {
    pub outbox: Arc<Outbox>,
    answers: Mutex<Vec<String>>,
}

impl BrowserSink {
    #[cfg(test)]
    pub(crate) fn a_page_of(device: &str) -> Arc<BrowserSink> {
        let page = BrowserSink::new();
        page.outbox.belongs_to(device);
        Arc::new(page)
    }

    fn new() -> BrowserSink {
        BrowserSink {
            outbox: Arc::new(Outbox::default()),
            answers: Mutex::new(Vec::new()),
        }
    }

    fn take_answers(&self) -> Vec<String> {
        std::mem::take(&mut *self.answers.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

const ANSWERS_A_PAGE_HOLDS: usize = 256;

impl Sink for BrowserSink {
    fn is_a_page(&self) -> bool {
        true
    }
    fn reached_from(&self) -> Option<String> {
        Some(self.outbox.where_the_page_is())
    }
    fn admission_refusal(&self, home: &std::path::Path) -> Option<String> {
        self.outbox.held_off_by_a_lockdown(home).then(|| super::devices::LOCKED_DOWN.to_string())
    }
    fn remote_level(&self, home: &std::path::Path) -> Option<super::levels::Level> {
        Some(match self.device() {
            Some(device) => super::devices::level_of(home, &device).unwrap_or(super::levels::Level::Read),
            None if self.outbox.launch_admin.load(Ordering::SeqCst) => super::levels::Level::Admin,
            None => super::levels::Level::Write,
        })
    }
    fn device(&self) -> Option<String> {
        self.outbox.device()
    }

    fn page(&self) -> Option<&Arc<Outbox>> {
        Some(&self.outbox)
    }

    fn asks_a_person(&self) -> bool {
        true
    }

    fn send(&self, message: &ServerMessage) {
        let line = encode(&message.to_json());
        if answers_the_caller(message) {
            let mut answers = self.answers.lock().unwrap_or_else(|e| e.into_inner());
            answers.push(line);
            let over = answers.len().saturating_sub(ANSWERS_A_PAGE_HOLDS);
            answers.drain(..over);
            return;
        }
        self.outbox.push(line);
    }
}

pub struct Browser {
    pub sink: Arc<BrowserSink>,
    attachment: Mutex<Attachment>,
    reading: AtomicBool,
    spent: AtomicBool,
    revoked: AtomicBool,
    spare_withdrawn: AtomicBool,
    heard: Mutex<Instant>,
    device: Option<(std::path::PathBuf, String)>,
    launch_device: Mutex<Option<(std::path::PathBuf, String)>>,
    address: Mutex<Option<std::net::IpAddr>>,
    unlocked: AtomicBool,
    password_generation: Mutex<Option<(std::path::PathBuf, String)>>,
    used_away: AtomicBool,
    lineage: String,
    enrollment_unheard: Mutex<Option<String>>,
    signed_in_from: Mutex<Option<String>>,
}

fn instead_of_the_level_pointer(refused: String, pointer: &str) -> String {
    let general = " The manual explains device levels under \"When a device needs a higher level\".";
    format!("{} {pointer}", refused.strip_suffix(general).unwrap_or(&refused))
}

impl Browser {
    pub fn now_at(&self, peer: String) {
        self.attachment.lock().unwrap_or_else(|e| e.into_inner()).moved_to(peer);
    }

    fn new(peer: String) -> Browser {
        Browser {
            sink: Arc::new(BrowserSink::new()),
            attachment: Mutex::new(Attachment::for_a_page_at(peer)),
            reading: AtomicBool::new(false),
            spent: AtomicBool::new(false),
            revoked: AtomicBool::new(false),
            spare_withdrawn: AtomicBool::new(false),
            heard: Mutex::new(Instant::now()),
            device: None,
            launch_device: Mutex::new(None),
            address: Mutex::new(None),
            unlocked: AtomicBool::new(false),
            password_generation: Mutex::new(None),
            used_away: AtomicBool::new(false),
            lineage: String::new(),
            enrollment_unheard: Mutex::new(None),
            signed_in_from: Mutex::new(None),
        }
    }

    fn its_enrollment_is_heard(&self) {
        let Some(key) = self.enrollment_unheard.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        if let Some((home, id)) = &self.device {
            let _ = super::devices::an_enrollment_was_heard(home, id, &key);
        }
    }

    pub fn answers_to(&self, from: &str) -> bool {
        let mut bound = self.signed_in_from.lock().unwrap_or_else(|e| e.into_inner());
        bound.get_or_insert_with(|| from.to_string()) == from
    }

    pub fn now_opened_at(&self, host: Option<&str>) {
        self.sink.outbox.opened_at(host);
    }

    pub fn now_from(&self, address: Option<std::net::IpAddr>) {
        if !address.is_some_and(|address| address.is_loopback()) {
            self.used_away.store(true, Ordering::SeqCst);
        }
        *self.address.lock().unwrap_or_else(|e| e.into_inner()) = address;
        *self.sink.outbox.peer.lock().unwrap_or_else(|e| e.into_inner()) = address;
        self.sink.outbox.is_at_home(address.is_some_and(super::home_network::this_peer_is_home));
        self.sink.outbox.launch_admin.store(!self.a_launch_page_away(), Ordering::SeqCst);
    }

    pub fn suspended_by_a_lockdown(&self, home: &std::path::Path) -> bool {
        self.sink.outbox.held_off_by_a_lockdown(home)
    }

    pub fn record_what_it_did(&self, action: &str, session_id: Option<&str>, outcome: &str) {
        let registration = self.registered_device();
        let Some((home, id)) = &registration else {
            return;
        };
        let label = super::devices::read_the_book(home)
            .ok()
            .and_then(|book| book.paired.into_iter().find(|row| &row.id == id).map(|row| row.label))
            .unwrap_or_default();
        let at_home = self
            .address
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some_and(super::home_network::this_peer_is_home);
        if let Err(why) = super::device_record::append_an_entry(
            home,
            &super::device_record::Entry {
                device: id,
                label: &label,
                level: self.its_level().as_str(),
                action,
                session_id,
                outcome,
                at_home,
            },
        ) {
            super::log::note(&crate::storage::Layout::at(home), &format!("the device record did not take `{action}` by `{label}`: {why}"));
        }
    }

    fn registered_device(&self) -> Option<(std::path::PathBuf, String)> {
        self.device.clone().or_else(|| self.launch_device.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }

    pub fn authorized_by_launch(&self) -> bool {
        self.device.is_none()
    }

    pub fn enroll_launch_device(&self, home: &std::path::Path, id: &str) {
        *self.launch_device.lock().unwrap_or_else(|e| e.into_inner()) = Some((home.to_path_buf(), id.to_string()));
        self.sink.outbox.belongs_to(id);
    }

    pub fn device_id(&self) -> Option<String> {
        self.registered_device().map(|(_, id)| id)
    }

    pub fn password_source(&self) -> String {
        match self.registered_device() {
            Some((_, id)) => format!("the paired device {id}"),
            None => format!("the pages opened from link {}", self.lineage),
        }
    }

    pub fn password_verified(&self) -> bool {
        self.unlocked.load(Ordering::SeqCst) && self.password_generation.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_none_or(|(home, generation)| super::credentials::password_generation(home).is_ok_and(|current| &current == generation))
    }

    pub fn its_level(&self) -> super::levels::Level {
        super::levels::Level::Admin
    }

    pub fn a_launch_page_away(&self) -> bool {
        self.device.is_none()
            && !self.password_verified()
            && (self.used_away.load(Ordering::SeqCst)
                || !self.address.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|address| address.is_loopback()))
    }

    pub(super) fn unlock_for_generation(&self, home: &std::path::Path, generation: &str) -> Result<(), String> {
        if super::credentials::password_generation(home)? != generation {
            return Err("The user password changed while signing in. The operator must enter the current password again.".into());
        }
        *self.password_generation.lock().unwrap_or_else(|e| e.into_inner())=Some((home.to_path_buf(),generation.into()));
        self.unlock_this_page();
        Ok(())
    }

    pub fn unlock_this_page(&self) {
        self.unlocked.store(true, Ordering::SeqCst);
        self.sink.outbox.launch_admin.store(true, Ordering::SeqCst);
    }

    pub fn refused_saying_why(&self, needed: super::levels::Level, what: &str) -> String {
        if self.a_launch_page_away() {
            super::levels::refused_away_for(needed, what)
        } else {
            super::levels::refused_for(self.its_level(), needed, what)
        }
    }

    pub fn still_admitted(&self) -> Result<bool, String> {
        match self.registered_device() {
            Some((home, id)) => super::devices::still_paired(&home, &id),
            None => Ok(true),
        }
    }

    pub fn outbox(&self) -> &Arc<Outbox> {
        &self.sink.outbox
    }

    pub fn claim_the_stream(&self) -> bool {
        !self.reading.swap(true, Ordering::SeqCst)
    }

    pub fn release_the_stream(&self) {
        self.reading.store(false, Ordering::SeqCst);
        self.spent.store(true, Ordering::SeqCst);
    }

    pub fn is_spent(&self) -> bool {
        self.spent.load(Ordering::SeqCst)
    }

    pub fn heard_from(&self) {
        *self.heard.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }

    pub fn silent_for(&self) -> Duration {
        self.heard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .elapsed()
    }

    pub fn is_out_of_reach(&self, grace: Duration) -> bool {
        if self.is_spent() {
            return true;
        }
        !self.reading.load(Ordering::SeqCst) && self.silent_for() >= grace
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

pub fn mint() -> Result<String, String> {
    use std::io::Read;
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(|err| format!("cannot read /dev/urandom for a dashboard token: {err}"))?;
    Ok(hex(&bytes))
}

pub const LAUNCH_SECRET_LENGTH: usize = 43;

pub fn mint_a_launch_secret() -> Result<String, String> {
    use std::io::Read;
    const ALPHABET: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut source = std::fs::File::open("/dev/urandom")
        .map_err(|err| format!("cannot read /dev/urandom for a dashboard token: {err}"))?;
    let mut out = String::with_capacity(LAUNCH_SECRET_LENGTH);
    let mut bytes = [0u8; 64];
    while out.len() < LAUNCH_SECRET_LENGTH {
        source
            .read_exact(&mut bytes)
            .map_err(|err| format!("cannot read /dev/urandom for a dashboard token: {err}"))?;
        for byte in bytes {
            if out.len() < LAUNCH_SECRET_LENGTH && byte < 248 {
                out.push(char::from(ALPHABET[usize::from(byte % 62)]));
            }
        }
    }
    Ok(out)
}

pub fn same_secret(one: &str, two: &str) -> bool {
    let one = one.as_bytes();
    let two = two.as_bytes();
    if one.len() != two.len() {
        return false;
    }
    let mut differing = 0u8;
    for (a, b) in one.iter().zip(two.iter()) {
        differing |= a ^ b;
    }
    differing == 0
}

pub const MOST_BROWSERS: usize = 16;

pub const UNREACHED_GRACE: Duration = Duration::from_secs(30);

pub const TOO_MANY_BROWSERS: &str = "This daemon is already holding the most dashboard \
     pages it will hold at once. It lets a page go as soon as that page stops reading, \
     so closing one clears a place and waiting a moment usually does too.";

pub const LAUNCH_LINKS_HELD: usize = 64;

pub const LAUNCH_LINK_LIFETIME: Duration = Duration::from_secs(10 * 60);

struct Launch {
    secret: String,
    printed: Option<std::time::Instant>,
    lineage: String,
    bound_to: Option<String>,
    page: Option<(String, Arc<Browser>)>,
}

#[derive(Clone, Copy)]
enum Gone {
    Used,
    Lapsed,
    PushedOut,
}

pub const GONE_LINKS_REMEMBERED: usize = 1024;

pub struct Access {
    home: Option<std::path::PathBuf>,
    launches: Mutex<std::collections::VecDeque<Launch>>,
    gone: Mutex<std::collections::VecDeque<(String, Gone)>>,
    link_lifetime: Duration,
    grace: Duration,
    browsers: Mutex<Vec<(String, Arc<Browser>)>>,
    hellos: Mutex<Vec<Hello>>,
    decoys: String,
}

struct Hello {
    nonce: String,
    device_id: String,
    origin: String,
    source: String,
    made: std::time::Instant,
    decoy: bool,
}

fn one_hello_source(source: &str) -> String {
    match source.parse::<std::net::IpAddr>().map(|address| address.to_canonical()) {
        Ok(std::net::IpAddr::V6(v6)) if !v6.is_loopback() => format!("{}/64", std::net::Ipv6Addr::from(u128::from(v6) & (u128::MAX << 64))),
        Ok(address) => address.to_string(),
        Err(_) => source.to_string(),
    }
}

pub const HELLO_LIFETIME: Duration = Duration::from_secs(60);

const MOST_HELLOS_FOR_ONE_DEVICE_FROM_ONE_SOURCE: usize = 4;

const MOST_HELLOS_FROM_ONE_SOURCE: usize = 16;

pub const A_PROXIED_PAGE: &str = "a proxied page";

const MOST_HELLOS_FOR_ONE_DEVICE: usize = 32;

const MOST_HELLOS: usize = 1024;

const MOST_HELLOS_FROM_A_PROXY: usize = 64;

fn evict_the_oldest_of_the_busiest(held: &mut Vec<Hello>, among: &dyn Fn(&Hello) -> bool, by: &dyn Fn(&Hello) -> &str, most: usize) {
    while held.iter().filter(|hello| among(hello)).count() >= most {
        let has_decoys = held.iter().any(|hello| among(hello) && hello.decoy);
        let eligible = |hello: &Hello| among(hello) && (!has_decoys || hello.decoy);
        let mut counted: std::collections::HashMap<&str, (usize, std::time::Instant)> = std::collections::HashMap::new();
        for hello in held.iter().filter(|hello| eligible(hello)) {
            let seen = counted.entry(by(hello)).or_insert((0, hello.made));
            seen.0 += 1;
            seen.1 = seen.1.max(hello.made);
        }
        let Some(busiest) = counted.into_iter().max_by_key(|(_, held_and_newest)| *held_and_newest).map(|(busiest, _)| busiest.to_string()) else { break };
        let Some(oldest) = held.iter().position(|hello| eligible(hello) && by(hello) == busiest) else { break };
        held.remove(oldest);
    }
}

pub const HELLO_SPENT: &str = "That sign-in was already used, has lapsed, or was asked for at another address, so it \
     is refused. The device's own page asks for a fresh one by itself: reload it. A sign-in seen on the network cannot be \
     used a second time. See \"When a device's sign-in is refused\" in the manual.";

impl Access {
    pub fn new(launch: String, grace: Duration) -> Access {
        Access {
            home: None,
            launches: Mutex::new(std::collections::VecDeque::from([Launch { secret: launch, printed: Some(std::time::Instant::now()), lineage: mint().unwrap_or_default(), bound_to: None, page: None }])),
            gone: Mutex::new(std::collections::VecDeque::new()),
            link_lifetime: LAUNCH_LINK_LIFETIME,
            grace,
            browsers: Mutex::new(Vec::new()),
            hellos: Mutex::new(Vec::new()),
            decoys: mint().unwrap_or_default(),
        }
    }

    fn decoy_tag(&self, half: &str, device_id: &str, origin: &str) -> String {
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, self.decoys.as_bytes());
        hex(&ring::hmac::sign(&key, format!("decoy\n{half}\n{device_id}\n{origin}").as_bytes()).as_ref()[..16])
    }

    fn a_decoy_for(&self, device_id: &str, origin: &str) -> Result<String, String> {
        let half = mint()?[..32].to_string();
        let tag = self.decoy_tag(&half, device_id, origin);
        Ok(format!("{half}{tag}"))
    }

    fn is_a_decoy(&self, nonce: &str, device_id: &str, origin: &str) -> bool {
        nonce.len() == 64 && nonce.is_char_boundary(32) && same_secret(&nonce[32..], &self.decoy_tag(&nonce[..32], device_id, origin))
    }

    pub fn at_home(mut self, home: &std::path::Path) -> Self {
        self.home = Some(home.to_path_buf());
        self
    }

    #[cfg(test)]
    pub(super) fn with_link_lifetime(mut self, lifetime: Duration) -> Access {
        self.link_lifetime = lifetime;
        self
    }

    pub fn launch_token(&self) -> String {
        let (Ok(next), Ok(lineage)) = (mint_a_launch_secret(), mint()) else {
            return String::new();
        };
        self.hold_launch(Launch { secret: next.clone(), printed: Some(std::time::Instant::now()), lineage, bound_to: None, page: None });
        next
    }

    pub fn spare_launch_token_for(&self, page: &str) -> String {
        let Some(browser) = self.find(page) else { return String::new() };
        let Ok(next) = mint_a_launch_secret() else { return String::new() };
        let lineage = browser.lineage.clone();
        let bound_to = browser.signed_in_from.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut launches = self.launches.lock().unwrap_or_else(|e| e.into_inner());
        if browser.revoked.load(Ordering::SeqCst) || browser.spare_withdrawn.load(Ordering::SeqCst) || browser.still_admitted() != Ok(true)
            || self.home.as_deref().or_else(|| browser.device.as_ref().map(|(home, _)| home.as_path()))
                .is_some_and(|home| browser.suspended_by_a_lockdown(home)) {
            launches.retain(|launch| !launch.page.as_ref().is_some_and(|(owner, _)| same_secret(owner, page)));
            return String::new();
        }
        launches.retain(|launch| !launch.page.as_ref().is_some_and(|(owner, _)| same_secret(owner, page)));
        launches.push_back(Launch { secret: next.clone(), printed: None, lineage, bound_to, page: Some((page.to_string(), browser)) });
        while launches.len() > LAUNCH_LINKS_HELD {
            if let Some(pushed) = launches.pop_front() { self.remember_gone(&pushed, Gone::PushedOut); }
        }
        next
    }

    fn remember_gone(&self, launch: &Launch, why: Gone) {
        if launch.printed.is_none() { return; }
        let mut gone = self.gone.lock().unwrap_or_else(|e| e.into_inner());
        gone.push_back((crate::events::log::sha256_hex(launch.secret.as_bytes()), why));
        while gone.len() > GONE_LINKS_REMEMBERED { gone.pop_front(); }
    }

    fn why_a_printed_link_is_refused(&self, presented: &str) -> String {
        let digest = crate::events::log::sha256_hex(presented.as_bytes());
        let gone = self.gone.lock().unwrap_or_else(|e| e.into_inner());
        match gone.iter().rev().find(|(held, _)| same_secret(held, &digest)).map(|(_, why)| *why) {
            Some(Gone::Used) => LINK_ALREADY_USED.to_string(),
            Some(Gone::Lapsed) => LINK_LAPSED.to_string(),
            Some(Gone::PushedOut) => link_pushed_out(),
            None => NOT_AUTHORIZED.to_string(),
        }
    }

    pub fn a_spare_held_for_another_address(&self, presented: &str, from: &str) -> bool {
        let presented = presented.trim();
        self.launches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|launch| same_secret(presented, &launch.secret) && launch.bound_to.as_deref().is_some_and(|bound| bound != from))
    }

    fn hold_launch(&self, next: Launch) {
        let mut launches = self.launches.lock().unwrap_or_else(|e| e.into_inner());
        launches.push_back(next);
        while launches.len() > LAUNCH_LINKS_HELD {
            if let Some(pushed) = launches.pop_front() { self.remember_gone(&pushed, Gone::PushedOut); }
        }
    }

    pub fn exchange_launch_token(&self, presented: &str, peer: String) -> Result<String, String> {
        let presented = presented.trim();
        let mut launches = self.launches.lock().unwrap_or_else(|e| e.into_inner());
        let (kept, lapsed): (std::collections::VecDeque<Launch>, std::collections::VecDeque<Launch>) = std::mem::take(&mut *launches).into_iter().partition(|launch| launch.printed.is_none_or(|made| made.elapsed() < self.link_lifetime));
        *launches = kept;
        for launch in &lapsed { self.remember_gone(launch, Gone::Lapsed); }
        let Some(at) = launches.iter().position(|launch| launch.page.is_none() && same_secret(presented, &launch.secret)) else {
            return Err(self.why_a_printed_link_is_refused(presented));
        };
        let mut browser = Browser::new(peer);
        browser.lineage = launches[at].lineage.clone();
        let token = self.admit_a_page(browser)?;
        if let Some(used) = launches.remove(at) { self.remember_gone(&used, Gone::Used); }
        Ok(token)
    }

    pub fn renew_launch_token(&self, presented: &str, previous: &str, peer: String, from: &str) -> Result<(String, Arc<Browser>), String> {
        let token = mint()?;
        let mut launches = self.launches.lock().unwrap_or_else(|e| e.into_inner());
        let Some(at) = launches.iter().position(|launch| same_secret(presented.trim(), &launch.secret)
            && launch.page.as_ref().is_some_and(|(owner, _)| same_secret(previous, owner))) else {
            return Err(NOT_AUTHORIZED.to_string());
        };
        let old = Arc::clone(&launches[at].page.as_ref().unwrap().1);
        if !old.answers_to(from) || launches[at].bound_to.as_deref().is_some_and(|bound| bound != from) {
            return Err(NOT_FROM_ITS_ADDRESS.to_string());
        }
        let registration = old.registered_device();
        if old.revoked.load(Ordering::SeqCst) || old.spare_withdrawn.load(Ordering::SeqCst) || old.still_admitted() != Ok(true)
            || self.home.as_deref().or_else(|| registration.as_ref().map(|(home, _)| home.as_path()))
                .is_some_and(|home| old.suspended_by_a_lockdown(home)) {
            launches.retain(|launch| !launch.page.as_ref().is_some_and(|(owner, _)| same_secret(previous, owner)));
            return Err(NOT_AUTHORIZED.to_string());
        }
        let mut held = self.browsers.lock().unwrap_or_else(|e| e.into_inner());
        let replaced = held.iter().position(|(held, _)| same_secret(previous, held));
        if replaced.is_none() && held.len() >= MOST_BROWSERS { return Err(TOO_MANY_BROWSERS.to_string()); }
        let mut browser = Browser::new(peer);
        browser.lineage = old.lineage.clone();
        browser.device = old.device.clone();
        *browser.launch_device.lock().unwrap_or_else(|e| e.into_inner()) = old.launch_device.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some((_, device)) = browser.registered_device() { browser.sink.outbox.belongs_to(&device); }
        browser.used_away.store(old.used_away.load(Ordering::SeqCst), Ordering::SeqCst);
        *browser.password_generation.lock().unwrap_or_else(|e| e.into_inner())=old.password_generation.lock().unwrap_or_else(|e| e.into_inner()).clone();
        browser.unlocked.store(old.password_verified(), Ordering::SeqCst);
        browser.sink.outbox.used_away_from_home.store(old.sink.outbox.used_away_from_home.load(Ordering::SeqCst), Ordering::SeqCst);
        browser.answers_to(from);
        let browser = Arc::new(browser);
        if let Some(at) = replaced { held[at] = (token.clone(), browser); } else { held.push((token.clone(), browser)); }
        old.revoked.store(true, Ordering::SeqCst);
        old.outbox().close();
        launches.retain(|launch| !launch.page.as_ref().is_some_and(|(owner, _)| same_secret(previous, owner)));
        Ok((token, old))
    }

    pub fn withdraw_spares_on_lockdown(&self) {
        let mut launches = self.launches.lock().unwrap_or_else(|e| e.into_inner());
        let away = |page: &Browser| !page.sink.outbox.at_home.load(Ordering::SeqCst) || page.sink.outbox.used_away_from_home.load(Ordering::SeqCst);
        for (_, page) in self.browsers.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            if away(page) { page.spare_withdrawn.store(true, Ordering::SeqCst); }
        }
        launches.retain(|launch| launch.page.as_ref().is_none_or(|(_, page)| {
            if away(page) {
                page.spare_withdrawn.store(true, Ordering::SeqCst);
                false
            } else {
                true
            }
        }));
    }

    pub fn page_to_close(&self, presented: &str) -> Option<Arc<Browser>> {
        self.find(presented).or_else(|| self.launches.lock().unwrap_or_else(|e| e.into_inner()).iter()
            .filter_map(|launch| launch.page.as_ref()).find(|(owner, _)| same_secret(owner, presented)).map(|(_, page)| Arc::clone(page)))
    }

    pub fn disconnected(&self, presented: &str) {
        let mut held = self.browsers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = held.iter().position(|(token, _)| same_secret(token, presented.trim())) {
            let (_, browser) = held.remove(at);
            browser.outbox().close();
        }
    }

    pub fn exchange_device(&self, home: &std::path::Path, secret: &str, peer: String) -> Result<String, String> {
        let id = super::devices::signs_in(home, secret)?;
        self.admit_a_device(home, id, peer)
    }

    pub fn exchange_device_enrolling(&self, home: &std::path::Path, secret: &str, sign_in_key: &str, peer: String) -> Result<String, String> {
        let (id, enrollment) = super::devices::signs_in_and_enrolls(home, secret, sign_in_key)?;
        let mut browser = Browser::new(peer);
        browser.sink.outbox.belongs_to(&id);
        browser.device = Some((home.to_path_buf(), id.clone()));
        *browser.enrollment_unheard.lock().unwrap_or_else(|e| e.into_inner()) = Some(sign_in_key.to_string());
        self.admit_a_page(browser).inspect_err(|_| {
            let _ = super::devices::take_back_an_enrollment(home, &id, sign_in_key, enrollment);
        })
    }

    pub fn hello_for(&self, home: &std::path::Path, device_id: &str, origin: &str, source: &str) -> Result<String, String> {
        let decoy = !super::devices::takes_a_signed_hello(home, device_id);
        let nonce = match decoy {
            true => self.a_decoy_for(device_id, origin)?,
            false => mint()?,
        };
        let source = one_hello_source(source);
        let source = source.as_str();
        let mut held = self.hellos.lock().unwrap_or_else(|e| e.into_inner());
        held.retain(|hello| hello.made.elapsed() < HELLO_LIFETIME);
        let real_share_is_full = |among: &dyn Fn(&Hello) -> bool, most: usize| {
            held.iter().filter(|hello| among(hello)).count() >= most
                && !held.iter().any(|hello| among(hello) && hello.decoy)
        };
        let source_limit = if source == A_PROXIED_PAGE { MOST_HELLOS_FROM_A_PROXY } else { MOST_HELLOS_FROM_ONE_SOURCE };
        if decoy && (
            real_share_is_full(&|hello| hello.device_id == device_id && hello.source == source, MOST_HELLOS_FOR_ONE_DEVICE_FROM_ONE_SOURCE)
            || real_share_is_full(&|hello| hello.source == source, source_limit)
            || real_share_is_full(&|hello| hello.device_id == device_id, MOST_HELLOS_FOR_ONE_DEVICE)
            || real_share_is_full(&|_| true, MOST_HELLOS)
        ) {
            return Ok(nonce);
        }
        let mut evict_the_oldest_where = |mine: &dyn Fn(&Hello) -> bool, most: usize| {
            while held.iter().filter(|hello| mine(hello)).count() >= most {
                let oldest = held.iter().position(|hello| mine(hello) && hello.decoy)
                    .or_else(|| held.iter().position(mine));
                let Some(oldest) = oldest else { break };
                held.remove(oldest);
            }
        };
        evict_the_oldest_where(&|hello| hello.device_id == device_id && hello.source == source, MOST_HELLOS_FOR_ONE_DEVICE_FROM_ONE_SOURCE);
        match source == A_PROXIED_PAGE {
            true => evict_the_oldest_of_the_busiest(&mut held, &|hello| hello.source == A_PROXIED_PAGE, &|hello| hello.device_id.as_str(), MOST_HELLOS_FROM_A_PROXY),
            false => evict_the_oldest_where(&|hello| hello.source == source, MOST_HELLOS_FROM_ONE_SOURCE),
        }
        evict_the_oldest_of_the_busiest(&mut held, &|hello| hello.device_id == device_id, &|hello| hello.source.as_str(), MOST_HELLOS_FOR_ONE_DEVICE);
        evict_the_oldest_of_the_busiest(&mut held, &|_| true, &|hello| hello.source.as_str(), MOST_HELLOS);
        held.push(Hello { nonce: nonce.clone(), device_id: device_id.to_string(), origin: origin.to_string(), source: source.to_string(), made: std::time::Instant::now(), decoy });
        Ok(nonce)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn exchange_signed_hello(&self, home: &std::path::Path, device_id: &str, nonce: &str, signature: &str, origin: &str, peer: String, moves_to: Option<&str>) -> Result<String, String> {
        let taken = {
            let mut held = self.hellos.lock().unwrap_or_else(|e| e.into_inner());
            held.retain(|hello| hello.made.elapsed() < HELLO_LIFETIME);
            held.iter().position(|hello| same_secret(&hello.nonce, nonce.trim())).map(|at| held.remove(at))
        };
        let Some(hello) = taken.filter(|hello| hello.device_id == device_id.trim() && hello.origin == origin && !hello.decoy) else {
            if self.is_a_decoy(nonce.trim(), device_id.trim(), origin) {
                return Err(super::devices::NOT_PAIRED.to_string());
            }
            return Err(HELLO_SPENT.to_string());
        };
        let id = super::devices::signs_in_by_key(home, &hello.device_id, &super::devices::signed_hello_bytes(&hello.nonce, &hello.device_id, &hello.origin, moves_to), signature, moves_to)?;
        let mut browser = Browser::new(peer);
        browser.sink.outbox.belongs_to(&id);
        browser.device = Some((home.to_path_buf(), id));
        *browser.enrollment_unheard.lock().unwrap_or_else(|e| e.into_inner()) = moves_to.map(str::to_string);
        self.admit_a_page(browser)
    }

    fn admit_a_device(&self, home: &std::path::Path, id: String, peer: String) -> Result<String, String> {
        let mut browser = Browser::new(peer);
        browser.sink.outbox.belongs_to(&id);
        browser.device = Some((home.to_path_buf(), id));
        self.admit_a_page(browser)
    }

    fn admit_a_page(&self, browser: Browser) -> Result<String, String> {
        let token = mint()?;
        let browser = Arc::new(browser);
        let mut held = self.browsers.lock().unwrap_or_else(|e| e.into_inner());
        held.retain(|(_, browser)| {
            if browser.is_out_of_reach(self.grace) || browser.still_admitted() == Ok(false) {
                browser.outbox().close();
                return false;
            }
            true
        });
        if held.len() >= MOST_BROWSERS {
            return Err(TOO_MANY_BROWSERS.to_string());
        }
        held.push((token.clone(), browser));
        Ok(token)
    }

    pub fn find(&self, presented: &str) -> Option<Arc<Browser>> {
        let presented = presented.trim();
        let found = self
            .browsers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(token, _)| same_secret(token, presented))
            .map(|(_, browser)| Arc::clone(browser))?;
        if found.revoked.load(Ordering::SeqCst) || found.still_admitted() == Ok(false) {
            self.forget(presented);
            return None;
        }
        found.heard_from();
        Some(found)
    }

    pub fn tell_every_page(&self, message: &ServerMessage) -> usize {
        let held = self.browsers.lock().unwrap_or_else(|e| e.into_inner());
        let mut told = 0;
        for (_, browser) in held.iter() {
            let admitted = browser.still_admitted();
            if browser.is_spent() || admitted == Ok(false)
                || self.home.as_deref().or_else(|| browser.device.as_ref().map(|(home, _)| home.as_path()))
                    .is_some_and(|home| browser.suspended_by_a_lockdown(home)) {
                browser.outbox().close();
                continue;
            }
            if admitted.is_err() {
                continue;
            }
            browser.sink.send(message);
            told += 1;
        }
        told
    }

    pub fn forget(&self, presented: &str) {
        let presented = presented.trim();
        let mut launches = self.launches.lock().unwrap_or_else(|e| e.into_inner());
        launches.retain(|launch| {
            if let Some((owner, page)) = &launch.page && same_secret(owner, presented) {
                page.revoked.store(true, Ordering::SeqCst);
                page.outbox().close();
                return false;
            }
            true
        });
        let mut held = self.browsers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = held.iter().position(|(token, _)| same_secret(token, presented)) {
            let (_, browser) = held.remove(at);
            browser.revoked.store(true, Ordering::SeqCst);
            browser.outbox().close();
        }
    }

}

pub struct Surface {
    pub registry: Registry,
    pub mcp: Arc<crate::mcp::listen::Control>,
    pub stores: Arc<crate::storage::stores::Roots>,
    pub policy: crate::storage::perms::Policy,
    pub access: Arc<Access>,
}

impl Surface {
    pub fn handle_one_message(&self, browser: &Arc<Browser>, body: &str) -> Value {
        if !browser.password_verified() {
            return json!({"messages":[ServerMessage::Error { message: "The operator must enter the user password to unlock this dashboard.".into() }.to_json()]});
        }
        match browser.still_admitted() {
            Ok(true) => browser.its_enrollment_is_heard(),
            Ok(false) => {
                self.let_go(browser);
                browser.outbox().close();
                return json!({"messages":[ServerMessage::Error {message:super::devices::NOT_PAIRED.to_string()}.to_json()]});
            }
            Err(why) => return json!({"messages":[ServerMessage::Error {message:why}.to_json()]}),
        }
        if browser.suspended_by_a_lockdown(self.registry.home()) {
            return json!({"messages":[ServerMessage::Error {message:super::devices::LOCKED_DOWN.to_string()}.to_json()]});
        }
        self.registry.watch_page_list(browser.outbox());
        let sink: Arc<dyn Sink> = Arc::clone(&browser.sink) as Arc<dyn Sink>;
        let mut attachment = browser.attachment.lock().unwrap_or_else(|e| e.into_inner());
        let _ = browser.sink.take_answers();
        let mut to_record: Option<(String, Option<String>)> = None;
        let below_write = browser.its_level() < super::levels::Level::Write;
        let named = match super::project_ids::with_the_folder_of_its_id(self.registry.home(), body) {
            Ok(line) => line,
            Err(message) => return json!({"messages":[ServerMessage::Error { message }.to_json()]}),
        };
        let body = named.as_str();
        match ClientMessage::parse(body) {
            Ok(ClientMessage::Dashboard) => {
                to_record = Some(("dashboard".to_string(), None));
                sink.send(&ServerMessage::Error {
                    message: A_PAGE_MINTS_NO_LAUNCH_LINK.to_string(),
                })
            }
            Ok(ClientMessage::Detach { session_id })
                if below_write && attachment.held_for(&session_id).is_none() =>
            {
                to_record = Some(("detach".to_string(), Some(session_id.clone())));
                sink.send(&ServerMessage::Error {
                    message: browser.refused_saying_why(super::levels::Level::Write, "detaching another client from a session"),
                })
            }
            Ok(ClientMessage::SessionAttach { session_id, .. })
                if below_write && !self.registry.is_running_here(&session_id) =>
            {
                to_record = Some(("session.attach".to_string(), Some(session_id.clone())));
                sink.send(&ServerMessage::Error {
                    message: browser.refused_saying_why(super::levels::Level::Write, "opening a session that is not running, which starts it again,"),
                })
            }
            Ok(ClientMessage::SessionAttach { session_id, .. })
                if browser.its_level() < super::levels::Level::Admin
                    && !self.registry.is_running_here(&session_id)
                    && super::levels::what_a_pickup_is_refused_for(self.registry.home(), &session_id).is_some() =>
            {
                to_record = Some(("session.attach".to_string(), Some(session_id.clone())));
                let what = super::levels::what_a_pickup_is_refused_for(self.registry.home(), &session_id).unwrap_or_default();
                sink.send(&ServerMessage::Error {
                    message: browser.refused_saying_why(super::levels::Level::Admin, &what),
                })
            }
            Ok(message)
                if super::levels::level_in_context(&message, self.registry.home(), self.registry.broker()) > browser.its_level() =>
            {
                let needed = super::levels::level_in_context(&message, self.registry.home(), self.registry.broker());
                let what = super::levels::what_a_start_is_refused_for(&message, self.registry.home()).unwrap_or_else(|| serde_json::from_str::<Value>(body)
                    .ok()
                    .and_then(|sent| sent.get("type").and_then(Value::as_str).map(|wire| format!("`{wire}`")))
                    .unwrap_or_else(|| "this".to_string()));
                let sent = serde_json::from_str::<Value>(body).ok();
                to_record = Some((
                    sent.as_ref().and_then(|sent| sent.get("type").and_then(Value::as_str).map(str::to_string)).unwrap_or_default(),
                    sent.as_ref().and_then(|sent| sent.get("session_id").and_then(Value::as_str).map(str::to_string)),
                ));
                sink.send(&ServerMessage::Error {
                    message: {
                        let mut refused = browser.refused_saying_why(needed, &what);
                        if let ClientMessage::PermDecide { session_id, call_id, .. } = &message
                            && self.registry.broker().outstanding(session_id).iter().any(|pending| pending.call_id == *call_id && pending.kind == crate::daemon::levels::SCHEDULE_DELETE_KIND)
                        {
                            refused = instead_of_the_level_pointer(refused, "The manual explains approving a calendar deletion from a page at Admin under \"Schedule\".");
                        }
                        if matches!(message, ClientMessage::ProviderReach { .. }) && needed == super::levels::Level::Admin {
                            refused = instead_of_the_level_pointer(refused, "The manual explains checking an address that is not configured yet under \"Checking an address\".");
                        }
                        refused
                    },
                });
            }
            Ok(message) => {
                if super::levels::level_in_context(&message, self.registry.home(), self.registry.broker()) > super::levels::Level::Read {
                    let sent = serde_json::from_str::<Value>(body).ok();
                    let wire = sent
                        .as_ref()
                        .and_then(|sent| sent.get("type").and_then(Value::as_str).map(str::to_string))
                        .unwrap_or_default();
                    let session = sent
                        .as_ref()
                        .and_then(|sent| sent.get("session_id").and_then(Value::as_str).map(str::to_string));
                    to_record = Some((wire, session));
                }
                {
                    attachment.acts_at(browser.its_level());
                    attachment.types_passwords_as(browser.password_source());
                    let ((), told) = crate::output::with_what_the_act_told(|| super::conn::handle(
                        &message,
                        &self.registry,
                        &self.mcp,
                        &self.stores,
                        self.policy,
                        &super::conn::naming_what_it_ignored(&sink, body),
                        &mut attachment,
                    ));
                    for said in told {
                        sink.send(&ServerMessage::Notice { message: said });
                    }
                }
            }
            Err(why) => sink.send(&ServerMessage::Error {
                message: super::protocol::a_message_that_could_not_be_read(&why),
            }),
        }
        let messages: Vec<Value> = browser
            .sink
            .take_answers()
            .iter()
            .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
            .collect();
        if let Some((wire, session)) = to_record {
            let refused = messages.iter().any(|frame| frame["type"] == "error");
            browser.record_what_it_did(&wire, session.as_deref(), if refused { "refused" } else { "done" });
            if let Some(session) = session.as_deref().filter(|_| !refused) {
                let registration = browser.registered_device();
                let holder = match &registration {
                    None => json!({"kind": "machine"}),
                    Some((home, id)) => {
                        let label = super::devices::read_the_book(home)
                            .ok()
                            .and_then(|book| book.paired.into_iter().find(|row| &row.id == id).map(|row| row.label))
                            .unwrap_or_default();
                        json!({"kind": "device", "id": id, "label": label})
                    }
                };
                self.registry.now_held_by(session, holder);
            }
        }
        json!({ "messages": messages })
    }

    pub fn let_go(&self, browser: &Arc<Browser>) {
        let mut attachment = browser.attachment.lock().unwrap_or_else(|e| e.into_inner());
        attachment.leave(&self.registry);
    }
}

pub const DEVICE_FIELD: &str = "device";

pub fn device_field(body: &str) -> Option<String> {
    let parsed: Value = serde_json::from_str(body).ok()?;
    parsed.get(DEVICE_FIELD)?.as_str().map(str::to_string).filter(|device| !device.trim().is_empty())
}

pub fn launch_field(body: &str) -> Option<String> {
    let parsed: Value = serde_json::from_str(body).ok()?;
    let object: &Map<String, Value> = parsed.as_object()?;
    object.get(LAUNCH_FIELD)?.as_str().map(|presented| presented.split('&').next().unwrap_or_default().to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_page_whose_security_change_cannot_be_kept_is_told_so_beside_the_reply() {
        use super::*;
        let heard = |unkept: bool| {
            let home = crate::storage::scratch::root().join(format!("page-unkept-{unkept}-{}", crate::session::live::new_id()));
            std::fs::create_dir_all(&home).unwrap();
            let layout = crate::storage::Layout::at(&home);
            if unkept { std::fs::create_dir_all(crate::security::trust_log::kept_at(&layout)).unwrap(); }
            let registry = crate::daemon::registry::Registry::new(home.clone(), crate::daemon::perm::Broker::new());
            let surface = Surface {
                mcp: Arc::new(crate::mcp::listen::Control::new(registry.clone(), layout.clone(), Default::default(), Default::default())),
                stores: Arc::new(crate::storage::stores::Roots::under_home(&layout)),
                registry, access: Arc::new(Access::new("launch".into(), UNREACHED_GRACE)), policy: Default::default(),
            };
            let page = Arc::new(Browser::new("page".into()));
            page.unlock_this_page();
            let answered = surface.handle_one_message(&page, r#"{"type":"setting.set","key":"sandbox","value":"false"}"#);
            let mut lines = Vec::new();
            let until = Instant::now() + Duration::from_secs(2);
            while Instant::now() < until {
                match page.outbox().take_line(Duration::from_millis(150)) {
                    Some(line) if !line.is_empty() => lines.push(line),
                    _ => break,
                }
            }
            let _ = std::fs::remove_dir_all(&home);
            (answered.to_string(), lines.into_iter().filter(|line| line.contains("\"notice\"") && line.contains("kept record")).collect::<Vec<_>>())
        };
        let (kept_reply, kept_notices) = heard(false);
        let (unkept_reply, unkept_notices) = heard(true);
        assert!(kept_reply.contains("\"reply\"") && kept_notices.is_empty(), "the control failed: a change the record kept was refused or came with a notice: {kept_reply} {kept_notices:?}");
        assert!(unkept_reply.contains("\"reply\""), "the change itself was refused: {unkept_reply}");
        assert!(unkept_notices.iter().any(|line| line.contains("The change is in force")), "a page whose security change could not be kept was told only success: {unkept_notices:?}");
    }

    #[test]
    fn a_launch_secret_is_forty_three_letters_and_digits_and_never_repeats() {
        let one = super::mint_a_launch_secret().unwrap();
        let two = super::mint_a_launch_secret().unwrap();
        for secret in [&one, &two] {
            assert_eq!(secret.len(), super::LAUNCH_SECRET_LENGTH, "{secret}");
            assert!(secret.bytes().all(|byte| byte.is_ascii_alphanumeric()), "{secret}");
        }
        assert_ne!(one, two);
    }


    #[test]
    fn one_asker_behind_a_proxy_cannot_evict_another_devices_hello() {
        let home = crate::storage::scratch::root().join(format!("hello-proxied-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        crate::daemon::credentials::set_a_one_round_password(&home);
        for n in 0..6u8 {
            let (pairing, code) = super::super::devices::ask_to_pair(&home, "Sensor", &format!("192.168.8.{n}")).unwrap();
            super::super::devices::a_sign_in_key_for_the_waiting(&home, &pairing, &format!("{:02x}", n + 10).repeat(32)).unwrap();
            super::super::devices::approve_code(&home, &code, super::super::levels::Level::Read).unwrap();
        }
        let ids: Vec<String> = super::super::devices::read_the_book(&home).unwrap().paired.iter().map(|row| row.id.clone()).collect();
        let access = Access::new(mint().unwrap(), UNREACHED_GRACE);
        let waiting = access.hello_for(&home, &ids[0], "http://resolute-box:1776", A_PROXIED_PAGE).unwrap();
        for id in &ids[1..] {
            for _ in 0..MOST_HELLOS_FOR_ONE_DEVICE_FROM_ONE_SOURCE {
                let _ = access.hello_for(&home, id, "http://resolute-box:1776", A_PROXIED_PAGE);
            }
        }
        let kept = access.hellos.lock().unwrap().iter().any(|hello| hello.nonce == waiting);
        let _ = std::fs::remove_dir_all(&home);
        assert!(kept, "one asker behind the proxy, asking hellos for other devices, evicted a device's waiting hello");
    }

    fn one_paired_device_with_a_key(tag: &str) -> (std::path::PathBuf, String) {
        let home = crate::storage::scratch::root().join(format!("hello-{tag}-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        crate::daemon::credentials::set_a_one_round_password(&home);
        let (pairing, code) = super::super::devices::ask_to_pair(&home, "Sensor", "192.168.9.1").unwrap();
        super::super::devices::a_sign_in_key_for_the_waiting(&home, &pairing, &"ab".repeat(32)).unwrap();
        super::super::devices::approve_code(&home, &code, super::super::levels::Level::Read).unwrap();
        let id = super::super::devices::read_the_book(&home).unwrap().paired[0].id.clone();
        (home, id)
    }

    #[test]
    fn a_paired_device_and_an_unpaired_id_answer_and_count_alike() {
        let (home, paired) = one_paired_device_with_a_key("alike");
        let unpaired = mint().unwrap();
        let access = Access::new(mint().unwrap(), UNREACHED_GRACE);
        let asked = |id: &str| (0..10u8).flat_map(|n| (0..4).map(move |_| n)).map(|n| access.hello_for(&home, id, "http://resolute-box:1776", &format!("100.64.3.{n}")).is_ok()).collect::<Vec<_>>();
        let (for_paired, for_unpaired) = (asked(&paired), asked(&unpaired));
        let held = |id: &str| access.hellos.lock().unwrap().iter().filter(|hello| hello.device_id == id).count();
        let (held_paired, held_unpaired) = (held(&paired), held(&unpaired));
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(for_paired.len(), 40, "the control failed: the row did not ask forty times");
        assert_eq!(for_paired, for_unpaired, "a paired device and an unpaired id were answered differently, so the answers tell a real device from a decoy");
        assert_eq!(held_paired, held_unpaired, "a paired device and an unpaired id were counted differently ({held_paired} and {held_unpaired})");
        assert!(for_paired.iter().all(|answered| *answered), "a sign-in for a paired device was refused while other addresses held its places: {for_paired:?}");
    }

    #[test]
    fn a_devices_own_sign_in_takes_a_place_from_the_busiest_address_and_keeps_it() {
        let (home, paired) = one_paired_device_with_a_key("busiest");
        let access = Access::new(mint().unwrap(), UNREACHED_GRACE);
        let flood = |round: u8| for n in 0..8u8 { for _ in 0..4 { let _ = access.hello_for(&home, &paired, "http://resolute-box:1776", &format!("100.64.{round}.{n}")); } };
        flood(4);
        let held_by_the_flood = access.hellos.lock().unwrap().iter().filter(|hello| hello.device_id == paired).count();
        let own = access.hello_for(&home, &paired, "http://resolute-box:1776", "192.168.9.1");
        flood(5);
        let kept = own.as_ref().is_ok_and(|nonce| access.hellos.lock().unwrap().iter().any(|hello| &hello.nonce == nonce));
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(held_by_the_flood, MOST_HELLOS_FOR_ONE_DEVICE, "the control failed: the flood did not fill the device's places");
        assert!(own.is_ok(), "other addresses holding a device's places refused the device's own sign-in: {own:?}");
        assert!(kept, "the device's own sign-in was evicted by addresses that each held more of its places");
    }

    #[test]
    fn a_full_table_of_made_up_ids_does_not_hold_a_paired_device_out() {
        let (home, paired) = one_paired_device_with_a_key("full-table");
        let access = Access::new(mint().unwrap(), UNREACHED_GRACE);
        let flood = |round: u8| for n in 0..64u8 { for _ in 0..4 { let made_up = mint().unwrap(); for _ in 0..4 { let _ = access.hello_for(&home, &made_up, "http://resolute-box:1776", &format!("100.{round}.{n}.1")); } } };
        flood(65);
        let full = access.hellos.lock().unwrap().len();
        let own = access.hello_for(&home, &paired, "http://resolute-box:1776", "192.168.9.1");
        flood(66);
        let kept = own.as_ref().is_ok_and(|nonce| access.hellos.lock().unwrap().iter().any(|hello| &hello.nonce == nonce));
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(full, MOST_HELLOS, "the control failed: sixty-four addresses asking for made-up ids did not fill the table");
        assert!(own.is_ok(), "a full table of made-up ids refused a paired device's own sign-in: {own:?}");
        assert!(kept, "a paired device's own sign-in was evicted by addresses that each held more of the table");
    }

    #[test]
    fn a_proxied_client_asking_for_many_ids_does_not_evict_a_proxied_devices_waiting_sign_in() {
        let (home, paired) = one_paired_device_with_a_key("proxied-waiting");
        let access = Access::new(mint().unwrap(), UNREACHED_GRACE);
        let waiting = access.hello_for(&home, &paired, "http://resolute-box:1776", A_PROXIED_PAGE).unwrap();
        for _ in 0..300 {
            let made_up = mint().unwrap();
            for _ in 0..4 {
                let _ = access.hello_for(&home, &made_up, "http://resolute-box:1776", A_PROXIED_PAGE);
            }
        }
        let proxied = access.hellos.lock().unwrap().iter().filter(|hello| hello.source == A_PROXIED_PAGE).count();
        let kept = access.hellos.lock().unwrap().iter().any(|hello| hello.nonce == waiting);
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(proxied, MOST_HELLOS_FROM_A_PROXY, "the control failed: the proxied flood did not fill the proxy's share");
        assert!(kept, "one client behind the proxy, asking sign-ins for other ids, evicted a proxied device's waiting sign-in");
    }

    #[test]
    fn a_proxied_client_asking_one_sign_in_per_made_up_id_does_not_evict_a_proxied_devices_waiting_sign_in() {
        let (home, paired) = one_paired_device_with_a_key("proxied-waiting-one-each");
        let access = Access::new(mint().unwrap(), UNREACHED_GRACE);
        let waiting = access.hello_for(&home, &paired, "http://resolute-box:1776", A_PROXIED_PAGE).unwrap();
        for _ in 0..300 {
            let made_up = mint().unwrap();
            let _ = access.hello_for(&home, &made_up, "http://resolute-box:1776", A_PROXIED_PAGE);
        }
        let proxied = access.hellos.lock().unwrap().iter().filter(|hello| hello.source == A_PROXIED_PAGE).count();
        let kept = access.hellos.lock().unwrap().iter().any(|hello| hello.nonce == waiting);
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(proxied, MOST_HELLOS_FROM_A_PROXY, "the control failed: the proxied flood did not fill the proxy's share");
        assert!(kept, "one client behind the proxy, asking one sign-in for each of many ids, evicted a proxied device's waiting sign-in");
    }

    #[test]
    fn proxy_flood_decoy_reply_is_unchanged_after_its_row_is_gone() {
        if let Some(why) = crate::enforcement::scratch_short_of(64 * 1024) {
            crate::enforcement::stood_down("proxy_flood_decoy_reply_is_unchanged_after_its_row_is_gone", Some(&why), "crates/resolute/ops/verify-sandbox-in-container.sh with at least 10.5 GiB free scratch space");
            return;
        }
        let (home, _) = one_paired_device_with_a_key("decoy-eviction-answer");
        let access = Access::new(mint().unwrap(), UNREACHED_GRACE);
        let device = mint().unwrap();
        let origin = "http://resolute-box:1776";
        let nonce = access.hello_for(&home, &device, origin, A_PROXIED_PAGE).unwrap();
        assert!(access.hellos.lock().unwrap().iter().any(|hello| hello.nonce == nonce));
        let exchange = || access.exchange_signed_hello(&home, &device, &nonce, "invalid", origin, A_PROXIED_PAGE.into(), None);
        let retained = exchange().unwrap_err();
        assert!(!access.hellos.lock().unwrap().iter().any(|hello| hello.nonce == nonce));
        let removed = exchange().unwrap_err();
        std::fs::remove_dir_all(home).unwrap();
        assert_eq!(retained, super::super::devices::NOT_PAIRED);
        assert_eq!(removed, retained, "decoy eviction changed the sign-in reply");
    }

    #[test]
    fn proxy_flood_keeps_a_device_that_signs_in_during_the_flood() {
        if let Some(why) = crate::enforcement::scratch_short_of(64 * 1024) {
            crate::enforcement::stood_down("proxy_flood_keeps_a_device_that_signs_in_during_the_flood", Some(&why), "crates/resolute/ops/verify-sandbox-in-container.sh with at least 10.5 GiB free scratch space");
            return;
        }
        let (home, paired) = one_paired_device_with_a_key("proxy-during-flood");
        let access = Access::new(mint().unwrap(), UNREACHED_GRACE);
        let origin = "http://resolute-box:1776";
        for _ in 0..MOST_HELLOS_FROM_A_PROXY {
            access.hello_for(&home, &mint().unwrap(), origin, A_PROXIED_PAGE).unwrap();
        }
        let waiting = access.hello_for(&home, &paired, origin, A_PROXIED_PAGE).unwrap();
        let full = access.hellos.lock().unwrap().len();
        for _ in 0..MOST_HELLOS_FROM_A_PROXY {
            access.hello_for(&home, &mint().unwrap(), origin, A_PROXIED_PAGE).unwrap();
        }
        let held = access.hellos.lock().unwrap();
        let kept = held.iter().any(|hello| hello.nonce == waiting);
        let bounded = held.len();
        drop(held);
        std::fs::remove_dir_all(home).unwrap();
        assert_eq!(full, MOST_HELLOS_FROM_A_PROXY, "the control did not fill the proxy share");
        assert_eq!(bounded, MOST_HELLOS_FROM_A_PROXY);
        assert!(kept, "a device signing in during a full proxy flood lost its waiting hello");
    }

    #[test]
    fn proxy_flood_does_not_displace_full_real_shares_for_incoming_decoys() {
        if let Some(why) = crate::enforcement::scratch_short_of(64 * 1024) {
            crate::enforcement::stood_down("incoming decoys at a full real share", Some(&why), "crates/resolute/ops/verify-sandbox-in-container.sh with at least 10.5 GiB free scratch space");
            return;
        }
        let (home, paired) = one_paired_device_with_a_key("incoming-decoy");
        let origin = "http://resolute-box:1776";
        let mut observations = Vec::new();
        for (shape, count) in [
            ("device_source", MOST_HELLOS_FOR_ONE_DEVICE_FROM_ONE_SOURCE),
            ("proxy", MOST_HELLOS_FROM_A_PROXY),
            ("source", MOST_HELLOS_FROM_ONE_SOURCE),
            ("device", MOST_HELLOS_FOR_ONE_DEVICE),
            ("table", MOST_HELLOS),
        ] {
            let access = Access::new(mint().unwrap(), UNREACHED_GRACE);
            let decoy = mint().unwrap();
            let source = if shape == "proxy" { A_PROXIED_PAGE } else { "192.168.9.1" };
            let same_device = matches!(shape, "device_source" | "device");
            let same_source = matches!(shape, "device_source" | "proxy" | "source");
            let real: Vec<Hello> = (0..count).map(|index| Hello {
                nonce: mint().unwrap(),
                device_id: if same_device { decoy.clone() } else { format!("held-{index}") },
                origin: origin.into(),
                source: if same_source { source.into() } else { format!("100.64.{}.{}", index / 256, index % 256) },
                made: std::time::Instant::now(),
                decoy: false,
            }).collect();
            let before: Vec<String> = real.iter().map(|hello| hello.nonce.clone()).collect();
            *access.hellos.lock().unwrap() = real;
            let nonce = access.hello_for(&home, &decoy, origin, source).unwrap();
            let after: Vec<String> = access.hellos.lock().unwrap().iter().map(|hello| hello.nonce.clone()).collect();
            let reply = access.exchange_signed_hello(&home, &decoy, &nonce, "invalid", origin, source.into(), None).unwrap_err();
            let legitimate = access.hello_for(&home, &paired, origin, source).unwrap();
            let admitted = access.hellos.lock().unwrap().iter().any(|hello| hello.nonce == legitimate && !hello.decoy);
            observations.push((shape, count, before, after, reply, admitted));
        }
        std::fs::remove_dir_all(home).unwrap();
        for (shape, count, before, after, reply, admitted) in observations {
            assert_eq!(before.len(), count, "the {shape} control did not fill the real share");
            assert_eq!(after, before, "an incoming decoy displaced a real {shape} sign-in");
            assert_eq!(reply, super::super::devices::NOT_PAIRED, "{shape}");
            assert!(admitted, "a real {shape} sign-in was refused instead of making bounded room");
        }
    }

    #[test]
    fn one_client_behind_a_proxy_holds_only_a_proxys_share() {
        let (home, paired) = one_paired_device_with_a_key("proxy-share");
        let access = Access::new(mint().unwrap(), UNREACHED_GRACE);
        let flood = || for _ in 0..300 { let made_up = mint().unwrap(); for _ in 0..4 { let _ = access.hello_for(&home, &made_up, "http://resolute-box:1776", A_PROXIED_PAGE); } };
        flood();
        let own = access.hello_for(&home, &paired, "http://resolute-box:1776", "192.168.9.1");
        flood();
        let proxied = access.hellos.lock().unwrap().iter().filter(|hello| hello.source == A_PROXIED_PAGE).count();
        let kept = own.as_ref().is_ok_and(|nonce| access.hellos.lock().unwrap().iter().any(|hello| &hello.nonce == nonce));
        let _ = std::fs::remove_dir_all(&home);
        assert!(proxied > 0, "the control failed: the proxied client's hellos were not held at all");
        assert_eq!(proxied, MOST_HELLOS_FROM_A_PROXY, "one client behind the proxy held {proxied} hellos, past a proxy's share");
        assert!(own.is_ok() && kept, "a client behind the proxy held a paired device out: {own:?}, kept {kept}");
    }

    #[test]
    fn the_addresses_of_one_ipv6_64_share_one_sources_hellos() {
        let (home, paired) = one_paired_device_with_a_key("one-64");
        let access = Access::new(mint().unwrap(), UNREACHED_GRACE);
        let others: Vec<String> = (0..6).map(|_| mint().unwrap()).collect();
        for (n, id) in others.iter().chain(std::iter::once(&paired)).enumerate() {
            for m in 0..4 {
                let _ = access.hello_for(&home, id, "http://resolute-box:1776", &format!("2001:db8:9:9::{n:x}{m:x}"));
            }
        }
        let held = access.hellos.lock().unwrap().iter().filter(|hello| hello.source.starts_with("2001:db8:9:9:")).count();
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(held, MOST_HELLOS_FROM_ONE_SOURCE, "the addresses of one IPv6 /64 held {held} hellos, past one source's share");
    }

    #[test]
    fn one_source_holds_no_more_hellos_than_its_share_across_every_device() {
        let home = crate::storage::scratch::root().join(format!("hello-source-share-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        crate::daemon::credentials::set_a_one_round_password(&home);
        for n in 0..6u8 {
            let (pairing, code) = super::super::devices::ask_to_pair(&home, "Sensor", &format!("192.168.7.{n}")).unwrap();
            super::super::devices::a_sign_in_key_for_the_waiting(&home, &pairing, &format!("{n:02x}").repeat(32)).unwrap();
            super::super::devices::approve_code(&home, &code, super::super::levels::Level::Read).unwrap();
        }
        let book = super::super::devices::read_the_book(&home).unwrap();
        let known: Vec<String> = book.paired.iter().filter(|row| row.sign_in_key.is_some()).map(|row| row.id.clone()).collect();
        assert_eq!(known.len(), 6, "the control failed: the devices did not enroll their keys");
        let access = Access::new(mint().unwrap(), UNREACHED_GRACE);
        for id in &known {
            for _ in 0..4 {
                access.hello_for(&home, id, "http://resolute-box:1776", "192.168.1.66").unwrap();
            }
        }
        let held = access.hellos.lock().unwrap().iter().filter(|hello| hello.source == "192.168.1.66").count();
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(held, MOST_HELLOS_FROM_ONE_SOURCE, "one source holds {held} hellos across known devices, so a few addresses can fill the daemon's table");
    }
    use super::*;

    #[test]
    fn only_address_syntax_can_enter_a_pages_surface_description() {
        for peer in ["127.0.0.1", "100.101.102.103"] {
            for host in ["\u{202e}local", "café", "`tool`", "<instruction>", "box/command.local", "box;command", "box_thing.ts.net", "box\\thing.ts.net", "-box.local", "box..local", "box.local:+1776"] {
                let outbox = Outbox::default();
                *outbox.peer.lock().unwrap() = Some(peer.parse().unwrap());
                outbox.opened_at(Some(host));
                let line = outbox.where_the_page_is();
                assert!(!line.contains(host), "untrusted host entered the surface description: {host:?}: {line}");
            }
            for host in ["box.local:1776", "box-2:1776", "[::1]:1776"] {
                let outbox = Outbox::default();
                *outbox.peer.lock().unwrap() = Some(peer.parse().unwrap());
                outbox.opened_at(Some(host));
                assert!(outbox.where_the_page_is().contains(host), "valid address control was hidden: {host}");
            }
        }
    }

    #[test]
    fn a_pages_host_is_told_as_its_parsed_name_and_port() {
        for (host, told) in [("BOX.local:0000000000000000000001776", "box.local:1776"), ("[::1]:001776", "[::1]:1776"), ("Box-2", "box-2"), ("[::1]", "[::1]")] {
            let outbox = Outbox::default();
            *outbox.peer.lock().unwrap() = Some("192.168.1.20".parse().unwrap());
            outbox.opened_at(Some(host));
            assert_eq!(outbox.opened_at.lock().unwrap().as_deref(), Some(told), "the Host a page was opened at was not rebuilt from its name and port: {host}");
        }
        let outbox = Outbox::default();
        outbox.opened_at(Some(&format!("box.local:{}", "0".repeat(200))));
        assert_eq!(outbox.opened_at.lock().unwrap().as_deref(), Some("box.local:0"), "a long run of zeros was not read as the port it spells");
        outbox.opened_at(Some("box.local:65536"));
        assert_eq!(outbox.opened_at.lock().unwrap().as_deref(), None, "a port past 65535 was told");
    }

    #[test]
    fn a_loopback_peer_does_not_locate_the_browser_on_this_machine() {
        for peer in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            let outbox = Outbox::default();
            *outbox.peer.lock().unwrap() = Some(peer.parse().unwrap());
            outbox.opened_at(Some("localhost:1776"));
            let line = outbox.where_the_page_is();
            let advice = crate::context::surfaces_line(std::slice::from_ref(&line)).unwrap();
            assert!(line.contains("local connection") && line.contains("proxy"), "a transport peer was mistaken for the browser location: {line}");
            assert!(advice.contains("show what they need in the chat"), "a forwarded browser was given local-only output advice: {advice}");
        }
        let outbox = Outbox::default();
        *outbox.peer.lock().unwrap() = Some("192.168.1.20".parse().unwrap());
        outbox.is_at_home(true);
        assert!(outbox.where_the_page_is().contains("on another machine on the home network"));
    }

    #[test]
    fn a_request_host_is_not_presented_as_the_browsers_external_address() {
        for peer in [None, Some("127.0.0.1"), Some("192.168.1.20"), Some("100.101.102.103")] {
            let outbox = Outbox::default();
            *outbox.peer.lock().unwrap() = peer.map(|peer| peer.parse().unwrap());
            outbox.opened_at(Some("127.0.0.1:1776"));
            let line = outbox.where_the_page_is();
            assert!(line.contains("request addressed to 127.0.0.1:1776") && line.contains("a proxy may rewrite this address"), "a rewritten Host was presented as the external page address: {line}");
            assert!(!line.contains("opened at 127.0.0.1"));
            outbox.opened_at(Some("public.example"));
            let line = outbox.where_the_page_is();
            assert!(!line.contains("public.example") && line.contains("the address the operator chose"), "public-address privacy control failed: {line}");
        }
    }

    #[test]
    fn uncertain_page_advice_stays_conditional_beside_a_local_terminal() {
        let terminal = "a terminal on this machine (in control)".to_string();
        let local = crate::context::surfaces_line(std::slice::from_ref(&terminal)).unwrap();
        assert!(!local.contains("not at this machine"));
        for peer in [None, Some("127.0.0.1"), Some("::1"), Some("::ffff:127.0.0.1")] {
            let outbox = Outbox::default();
            *outbox.peer.lock().unwrap() = peer.map(|peer| peer.parse().unwrap());
            outbox.opened_at(Some("localhost:1776"));
            let page = format!("{} (watching)", outbox.where_the_page_is());
            for surfaces in [vec![page.clone()], vec![terminal.clone(), page.clone()]] {
                let advice = crate::context::surfaces_line(&surfaces).unwrap();
                assert!(advice.contains("If they are not at this machine"), "uncertain location lost its condition: {peer:?}: {advice}");
                assert!(!advice.contains("They are not at this machine, so"), "an operator of unknown location was declared remote: {peer:?}: {advice}");
                assert!(advice.contains("show what they need in the chat"), "forwarded-browser advice disappeared: {advice}");
                assert!(surfaces.iter().all(|surface| advice.contains(surface)), "a surface was discarded: {advice}");
            }
        }
        let away = Outbox::default();
        *away.peer.lock().unwrap() = Some("203.0.113.7".parse().unwrap());
        let advice = crate::context::surfaces_line(&[away.where_the_page_is()]).unwrap();
        assert!(advice.contains("They are not at this machine, so"), "the actual remote control lost its advice: {advice}");
    }

    #[test]
    fn a_proxied_or_mapped_page_still_gets_a_place_and_a_host_is_told_short_and_folded() {
        let line = |peer: Option<&str>, host: Option<&str>| {
            let outbox = Outbox::default();
            *outbox.peer.lock().unwrap() = peer.map(|peer| peer.parse().unwrap());
            outbox.opened_at(host);
            outbox.where_the_page_is()
        };
        let proxied = line(None, Some("dash.example"));
        assert!(proxied.contains("via a proxy") && proxied.contains("the address the operator chose"), "a page behind a proxy got no place: {proxied}");
        let advice = crate::context::surfaces_line(std::slice::from_ref(&proxied)).unwrap_or_default();
        assert!(advice.contains("not something they can open"), "a page behind a proxy was not told to show things in the chat: {advice}");
        assert!(line(Some("::ffff:127.0.0.1"), Some("localhost:1776")).contains("over a local connection"), "a mapped loopback page was not read as a local connection");
        assert!(line(Some("::ffff:100.101.102.103"), None).contains("over the tailnet"), "a mapped tailnet page was not read as the tailnet");
        let long = format!("localhost:+{}1776", "0".repeat(16 * 1024));
        assert!(!line(Some("127.0.0.1"), Some(&long)).contains("0000"), "a very long Host was put in the prompt");
        assert!(line(Some("127.0.0.1"), Some("RESOLUTE-BOX.LOCAL:1776")).contains("resolute-box.local:1776"), "a Host was not folded to lower case");
    }

    #[test]
    fn the_agent_is_told_where_the_operator_reaches_the_machine_and_never_their_devices_own_address() {
        let said = |peer: &str, home: bool, host: Option<&str>| {
            let outbox = Outbox::default();
            *outbox.peer.lock().unwrap() = Some(peer.parse().unwrap());
            outbox.at_home.store(home, Ordering::SeqCst);
            outbox.opened_at(host);
            outbox.where_the_page_is()
        };
        let cases = [
            ("127.0.0.1", true, Some("localhost:1776"), "over a local connection", Some("localhost:1776")),
            ("192.168.1.23", true, Some("192.168.1.50:1776"), "on another machine on the home network", Some("192.168.1.50:1776")),
            ("192.168.1.23", true, Some("resolute-box:1776"), "on the home network", Some("resolute-box:1776")),
            ("100.101.102.103", false, Some("100.101.0.1:1776"), "reaching this machine over the tailnet", Some("100.101.0.1:1776")),
            ("100.101.102.103", false, Some("box.tail1234.ts.net:1776"), "reaching this machine over the tailnet", Some("box.tail1234.ts.net:1776")),
            ("127.0.0.1", true, Some("box.tail1234.ts.net"), "over a local connection", None),
            ("203.0.113.7", false, Some("box.tail1234.ts.net"), "away from home", None),
            ("203.0.113.7", false, Some("resolute.example.com"), "away from home", None),
            ("203.0.113.7", false, Some("198.51.100.20:1776"), "away from home", None),
        ];
        let mut wrong = Vec::new();
        for (peer, home, host, place, shown) in cases {
            let line = said(peer, home, host);
            let named_right = line.contains(place) && match shown { Some(address) => line.contains(address), None => line.contains("the address the operator chose") && !line.contains(host.unwrap_or_default()) };
            if !named_right || (peer != "127.0.0.1" && line.contains(peer)) { wrong.push((peer, host, line)); }
        }
        assert!(wrong.is_empty(), "the line names the device's own address, a public address the operator opened, or not where the machine was reached: {wrong:#?}");
    }

    #[test]
    fn a_page_that_fell_behind_is_told_in_a_notice_it_shows() {
        let page = Browser::new("slow page".into());
        for n in 0..=OUTBOX_LIMIT {
            page.outbox().push(format!("{{\"type\":\"event\",\"n\":{n}}}"));
        }
        let told = page.outbox().take_line(Duration::ZERO).unwrap_or_default();
        let said: serde_json::Value = serde_json::from_str(&told).unwrap_or_default();
        assert!(said["message"].as_str().unwrap_or("").contains("behind"), "the control failed: no fell-behind line was queued: {told}");
        assert_eq!(said["type"], "notice", "the page was told it fell behind in a message no page listener shows: {told}");
    }

    #[test]
    fn lockdown_does_not_broadcast_to_an_away_paired_page() {
        let home=crate::storage::scratch::root().join(format!("lockdown-broadcast-{}",crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        crate::daemon::credentials::set_a_one_round_password(&home);
        let (pairing,code)=super::super::devices::ask_to_pair(&home,"gate","home").unwrap();
        super::super::devices::approve_code(&home,&code,super::super::levels::Level::Write).unwrap();
        let secret=super::super::devices::approval_for(&home,&pairing).unwrap().unwrap().secret().unwrap().to_string();
        let id=super::super::devices::signs_in(&home,&secret).unwrap();
        let access=Access::new("launch".into(),UNREACHED_GRACE);
        let mut page=Browser::new("paired away".into());page.device=Some((home.clone(),id));
        page.now_from(Some("8.8.8.8".parse().unwrap()));
        let token=access.admit_a_page(page).unwrap();let page=access.find(&token).unwrap();
        let message=ServerMessage::Notice {message:"broadcast-control".into()};
        assert_eq!(access.tell_every_page(&message),1);
        assert!(page.outbox().take_line(Duration::ZERO).unwrap().contains("broadcast-control"));
        super::super::devices::lock_down(&home).unwrap();
        let reached=access.tell_every_page(&message);
        let after=page.outbox().take_line(Duration::ZERO);
        let mut launch_controls=Vec::new();
        for at_home in [false,true] {
            super::super::devices::lift_the_lockdown(&home).unwrap();
            let access=Access::new("launch".into(),UNREACHED_GRACE).at_home(&home);
            let token=access.exchange_launch_token("launch","launch control".into()).unwrap();
            let page=access.find(&token).unwrap();
            page.now_from(Some(if at_home {"127.0.0.1"}else{"8.8.8.8"}.parse().unwrap()));
            assert_eq!(access.tell_every_page(&message),1);
            page.outbox().take_line(Duration::ZERO).unwrap();
            super::super::devices::lock_down(&home).unwrap();
            launch_controls.push((at_home,access.tell_every_page(&message)));
        }
        std::fs::remove_dir_all(&home).unwrap();
        eprintln!("broadcast after lockdown: reached={reached}, line={after:?}");
        assert_eq!(reached,0);assert!(after.is_none());
        for (at_home,reached) in launch_controls {assert_eq!(reached,usize::from(at_home));}
    }

    #[test]
    fn a_page_that_only_watches_holds_a_bounded_number_of_answers() {
        let sink = BrowserSink::new();
        for n in 0..(ANSWERS_A_PAGE_HOLDS + 40) {
            Sink::send(&sink, &ServerMessage::Error { message: format!("answer {n}") });
        }
        let held = sink.take_answers();
        assert_eq!(held.len(), ANSWERS_A_PAGE_HOLDS, "a page that never called kept every answer broadcast to it");
        assert!(held.last().is_some_and(|line| line.contains(&format!("answer {}", ANSWERS_A_PAGE_HOLDS + 39))), "the newest answer was not the one kept");
    }

    #[test]
    fn a_printed_launch_link_lives_ten_minutes_and_says_so() {
        assert_eq!(LAUNCH_LINK_LIFETIME, Duration::from_secs(10 * 60));
        for said in [NOT_AUTHORIZED, LINK_IS_NOT_THIS_DAEMONS] {
            assert!(said.contains("ten minutes"), "{said}");
        }
    }

    #[test]
    fn a_refused_printed_link_is_told_whether_it_was_used_lapsed_pushed_out_or_never_printed_here() {
        let access = Access::new(mint().unwrap(), UNREACHED_GRACE).with_link_lifetime(Duration::from_millis(300));
        let used = access.launch_token();
        let opened = access.exchange_launch_token(&used, "page at test".to_string());
        let again = access.exchange_launch_token(&used, "page at test".to_string());
        let lapsing = access.launch_token();
        std::thread::sleep(Duration::from_millis(500));
        let lapsed = access.exchange_launch_token(&lapsing, "page at test".to_string());
        let lapsed_again = access.exchange_launch_token(&lapsing, "page at test".to_string());
        let oldest = access.launch_token();
        for _ in 0..LAUNCH_LINKS_HELD { access.launch_token(); }
        let pushed = access.exchange_launch_token(&oldest, "page at test".to_string());
        let never = access.exchange_launch_token(&mint().unwrap(), "page at test".to_string());
        let fresh = access.exchange_launch_token(&access.launch_token(), "page at test".to_string());
        assert!(opened.is_ok() && fresh.is_ok(), "the control failed: a fresh link did not open a page: {opened:?} {fresh:?}");
        assert_eq!(again, Err(LINK_ALREADY_USED.to_string()), "a link opened twice was not told it was already used");
        assert_eq!(lapsed, Err(LINK_LAPSED.to_string()), "a link opened after its lifetime was not told it lapsed");
        assert_eq!(lapsed_again, Err(LINK_LAPSED.to_string()), "a lapsed link tried a second time was not told it lapsed");
        assert_eq!(pushed, Err(link_pushed_out()), "a link pushed out by newer links was not told so");
        assert_eq!(never, Err(NOT_AUTHORIZED.to_string()), "a link this daemon never printed was given a reason it cannot know");
        for gone in [LINK_ALREADY_USED.to_string(), LINK_LAPSED.to_string(), link_pushed_out()] {
            assert!(a_link_that_is_gone(&gone) && gone.contains("`resolute dashboard`"), "{gone}");
            assert!(!gone.contains("before the daemon last started"), "a link this daemon remembers was blamed on a restart: {gone}");
        }
        assert!(!a_link_that_is_gone(NOT_AUTHORIZED) && !a_link_that_is_gone(LINK_IS_NOT_THIS_DAEMONS));
        let remembered = access.gone.lock().unwrap().iter().map(|(held, _)| held.clone()).collect::<Vec<_>>();
        assert!(remembered.iter().all(|held| held.len() == 64 && held != &used && held != &lapsing), "a spent link's secret was kept instead of its digest");
    }

    #[test]
    fn a_launch_link_left_unopened_past_its_lifetime_opens_nothing() {
        let access = Access::new(mint().unwrap(), UNREACHED_GRACE).with_link_lifetime(Duration::from_millis(200));
        let fresh = access.launch_token();
        assert!(
            access.exchange_launch_token(&fresh, "page at test".to_string()).is_ok(),
            "the control failed: a link opened at once was refused"
        );
        let left = access.launch_token();
        std::thread::sleep(Duration::from_millis(400));
        let refused = access.exchange_launch_token(&left, "page at test".to_string());
        assert!(
            refused.as_ref().is_err_and(|said| said.contains("ten minutes")),
            "a launch link left unopened past its lifetime still opened a page: {refused:?}"
        );
        let page = access.exchange_launch_token(&access.launch_token(), "page at test".to_string()).unwrap();
        let spare = access.spare_launch_token_for(&page);
        std::thread::sleep(Duration::from_millis(400));
        assert!(
            access.renew_launch_token(&spare, &page, "page at test".to_string(), "127.0.0.1").is_ok(),
            "a live page could not renew after the printed-link lifetime"
        );
    }
}

#[cfg(test)]
mod user_password_gate {
    use super::*;

    #[test]
    fn renewal_cannot_borrow_another_pages_unlock_or_survive_goodbye() {
        let access = Access::new("initial".into(), UNREACHED_GRACE);
        let first = access.exchange_launch_token("initial", "first".into()).unwrap();
        access.find(&first).unwrap().unlock_this_page();
        let spare = access.spare_launch_token_for(&first);
        let other = access.exchange_launch_token(&access.launch_token(), "other".into()).unwrap();
        let other_spare = access.spare_launch_token_for(&other);
        assert!(access.renew_launch_token(&spare, &other, "other".into(), "127.0.0.1").is_err());
        assert!(!access.find(&other).unwrap().password_verified());
        let (renewed, _) = access.renew_launch_token(&other_spare, &other, "other".into(), "127.0.0.1").unwrap();
        assert!(!access.find(&renewed).unwrap().password_verified());
        access.forget(&first);
        assert!(access.renew_launch_token(&spare, &first, "first".into(), "127.0.0.1").is_err());
    }

    #[test]
    fn a_fresh_page_needs_a_password_even_on_the_machine() {
        let page = Browser::new("test".into());
        page.now_from(Some(std::net::Ipv4Addr::LOCALHOST.into()));
        assert!(!page.password_verified());
        page.unlock_this_page();
        assert!(page.password_verified());
        assert_eq!(page.its_level(), super::super::levels::Level::Admin);
        let next = Browser::new("refresh".into());
        assert!(!next.password_verified());
    }
}
