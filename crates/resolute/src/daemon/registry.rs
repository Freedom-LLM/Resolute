use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::perm::Broker;
use super::protocol::{Answer, Role, ServerMessage, View};
use super::sessions::{DetachReason, DetachedSession, SessionSupervisor};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remedy {
    Command,
    Method,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PickUp {
    Allowed,
    Refused,
}

pub fn a_watcher_cannot_pick_up(id: &str) -> String {
    format!(
        "Session {id} is not running in this daemon. A client that may only watch can subscribe to a \
         running session; picking a stopped one up again is the operator's (`resolute resume {id}`)."
    )
}

pub enum Absent {
    Terminal { state: String },
    Unexaminable { err: String },
    WrittenByANewerBinary { why: String },
    Unknown,
}

impl Absent {
    pub fn told_to(&self, id: &str, remedy: Remedy) -> String {
        match self {
            Absent::Terminal { state } => {
                let ended = crate::session::state::State::parse(state).map_or(state.as_str(), |state| state.in_words());
                let record = match remedy {
                    Remedy::Command => format!("`resolute log {id}` shows its record."),
                    Remedy::Method => "`chronicle.run` reads its record using `session_id`.".to_string(),
                };
                format!("Session {id} has already ended ({ended}), so it cannot be attached or resumed. {record}")
            }
            Absent::Unexaminable { err } => format!(
                "Session {id} has a record that cannot be examined: {err}. Whether it \
                 can be attached cannot be answered until it can be read."
            ),
            Absent::WrittenByANewerBinary { why } => format!(
                "Session {id} is held out of this daemon and was not opened: {why}"
            ),
            Absent::Unknown => {
                let next = match remedy {
                    Remedy::Command => "List the sessions it does with `resolute sessions`.",
                    Remedy::Method => "List the sessions it does with `session.list`.",
                };
                format!("Session {id} is not one this daemon knows. {next}")
            }
        }
    }
}

pub trait Sink: Send + Sync {
    fn tty(&self) -> crate::cli::ui::term::Tty { crate::cli::ui::term::Tty::Interactive }
    fn send(&self, message: &ServerMessage);
    fn device(&self) -> Option<String>;
    fn asks_a_person(&self) -> bool;
    fn input_operator(&self) -> String { self.device().map(|id| format!("device {id}")).unwrap_or_else(crate::cli::operator_name) }
    fn admission_refusal(&self, _home: &std::path::Path) -> Option<String> { None }
    fn is_a_page(&self) -> bool { false }
    fn reached_from(&self) -> Option<String> { None }
    fn page(&self) -> Option<&Arc<super::browser::Outbox>> { None }
    fn remote_level(&self, home: &std::path::Path) -> Option<super::levels::Level> {
        self.device().map(|device| super::devices::level_of(home, &device).unwrap_or(super::levels::Level::Read))
    }
}

pub struct Client {
    pub id: u64,
    pub view: View,
    role: Mutex<Role>,
    sink: Arc<dyn Sink>,
    told_it_cannot_type: AtomicBool,
    control_taken: AtomicBool,
    permissions_replayed: Mutex<std::collections::HashSet<(String, String)>>,
}

impl Client {
    pub fn role(&self) -> Role {
        *self.role.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn send(&self, message: &ServerMessage) {
        if let ServerMessage::PermRequest { session_id, call_id, .. } = message {
            let mut replayed = self.permissions_replayed.lock().unwrap_or_else(|e| e.into_inner());
            if replayed.remove(&(session_id.clone(), call_id.clone())) { return; }
            self.sink.send(message);
        } else {
            self.sink.send(message);
        }
    }

    fn replay_permission(&self, pending: &super::perm::Pending) {
        let mut replayed = self.permissions_replayed.lock().unwrap_or_else(|e| e.into_inner());
        replayed.insert((pending.session_id.clone(), pending.call_id.clone()));
        self.sink.send(&pending.to_message());
    }

    fn device(&self) -> Option<String> {
        self.sink.device()
    }

    fn is_a_page(&self) -> bool {
        self.sink.is_a_page() || self.device().is_some()
    }

    fn asks_a_person(&self) -> bool {
        self.sink.asks_a_person()
    }

    fn a_page_that_can_be_asked(&self, home: &std::path::Path) -> bool {
        self.sink.page().is_some_and(|page| page.can_be_asked(home))
    }

    fn page_heard(&self) -> Option<usize> {
        self.sink.page().map(|page| Arc::as_ptr(page) as usize)
    }
}

fn new_input_id() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    format!("daemon:{}:{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))
}

#[derive(Default)]
struct Input {
    identities: VecDeque<(usize, String)>,
    queue: VecDeque<u8>,
    remote_principals: Vec<(std::path::PathBuf, Arc<dyn Sink>)>,
    origins: VecDeque<(usize, String)>,
    typed_ranges: VecDeque<(u64, u64)>,
    closed: bool,
    secret_answer: Option<Vec<u8>>,
    received: u64,
    consumed: u64,
}

impl Input {
    fn extend_from(&mut self, bytes: &[u8], operator: String) {
        self.extend_identified(bytes, operator, new_input_id());
    }

    fn extend_identified(&mut self, bytes: &[u8], operator: String, input_id: String) {
        if !bytes.is_empty() { self.identities.push_back((bytes.len(), input_id)); }
        if self.origins.is_empty() && !self.queue.is_empty() { self.origins.push_back((self.queue.len(), crate::cli::operator_name())); }
        if !bytes.is_empty() {
            match self.origins.back_mut() {
                Some((length, previous)) if *previous == operator => *length += bytes.len(),
                _ => self.origins.push_back((bytes.len(), operator)),
            }
        }
        self.queue.extend(bytes.iter().copied());
        self.received += bytes.len() as u64;
    }

    fn consume_origins(&mut self, mut bytes: usize) -> Vec<String> {
        let mut operators = Vec::new();
        while bytes > 0 {
            let Some((length, operator)) = self.origins.pop_front() else { break; };
            if !operators.contains(&operator) { operators.push(operator.clone()); }
            let take = length.min(bytes);
            bytes -= take;
            if take < length { self.origins.push_front((length - take, operator)); }
        }
        operators
    }

    fn remove_origins(&mut self, at: usize, bytes: usize) {
        for spans in [&mut self.origins, &mut self.identities] {
            let mut start = 0;
            spans.retain_mut(|(length, _)| {
                let end = start + *length;
                let overlap = end.min(at + bytes).saturating_sub(start.max(at));
                *length -= overlap;
                start = end;
                *length > 0
            });
        }
    }

    fn consume_identity(&mut self, bytes: usize) -> String {
        let Some((length, id)) = self.identities.pop_front() else { return new_input_id(); };
        if bytes < length { self.identities.push_front((length - bytes, id.clone())); }
        id
    }


    fn add_principal(&mut self, principal: Option<(std::path::PathBuf, Arc<dyn Sink>)>) {
        if let Some((home, sink)) = principal && sink.remote_level(&home).is_some() && !self.remote_principals.iter().any(|(_, existing)| Arc::ptr_eq(existing, &sink)) {
            self.remote_principals.push((home, sink));
        }
    }

    fn refusal(principals: &[(std::path::PathBuf, Arc<dyn Sink>)], needs: impl Fn(&std::path::Path) -> super::levels::Level, what: &str) -> Option<String> {
        principals.iter().find_map(|(home, sink)| {
            if let Some(why) = sink.admission_refusal(home) { return Some(why); }
            let level = sink.remote_level(home)?;
            let needed = needs(home);
            (level < needed).then(|| if sink.device().is_some() { super::levels::refused_for(level, needed, what) } else { super::levels::refused_away_for(needed, what) })
        })
    }

    fn drop_the_unread_secret(&mut self) {
        let Some(secret) = self.secret_answer.take() else { return };
        let queued = self.queue.make_contiguous();
        if let Some(at) = queued.windows(secret.len()).position(|window| window == secret.as_slice()) {
            self.remove_origins(at, secret.len());
            self.queue.drain(at..at + secret.len());
            self.consumed += secret.len() as u64;
        }
    }
}

#[derive(Default)]
struct LastTurn(AtomicU8);

impl LastTurn {
    const FAILED: u8 = 1;
    const UNREACHED: u8 = 2;

    fn hold_outcome(&self, failed: bool, unreached: bool) {
        let mut held = 0;
        if failed {
            held |= Self::FAILED;
        }
        if unreached {
            held |= Self::UNREACHED;
        }
        self.0.store(held, Ordering::SeqCst);
    }

    fn settle(&self, failed: bool) {
        let _ = self.0.try_update(Ordering::SeqCst, Ordering::SeqCst, |held| {
            Some(if failed { held | Self::FAILED } else { 0 })
        });
    }

    fn failed_and_unreached(&self) -> (bool, bool) {
        let held = self.0.load(Ordering::SeqCst);
        (held & Self::FAILED != 0, held & Self::UNREACHED != 0)
    }
}

pub struct Session {
    pub id: String,
    pub project_path: String,
    project_identity: Option<(u64, u64, Option<u128>)>,
    model: Mutex<String>,
    fell_back_to: Mutex<Option<String>>,
    headless_parent: Option<String>,
    started: Instant,
    began_epoch: i64,
    state: Mutex<crate::session::state::State>,
    worked_to: Mutex<Option<crate::session::state::State>>,
    state_since: Mutex<Instant>,
    clients: Mutex<Vec<Arc<Client>>>,
    input: Mutex<Input>,
    terminal_preamble: Mutex<Vec<u8>>,
    ready: Condvar,
    size: Mutex<(u16, u16)>,
    turns: AtomicU64,
    last_turn: LastTurn,
    model_error: Option<String>,
    offered: Mutex<Option<Vec<String>>>,
    mcp_offered: Mutex<Option<Vec<crate::session::turn::McpToolCount>>>,
    finished: AtomicBool,
    unanswered: Mutex<Option<String>>,
    kill_reason: Mutex<Option<String>>,
    killed: Arc<AtomicBool>,
    ending: Arc<AtomicBool>,
    turn_cancel: Arc<AtomicBool>,
    stopping: Mutex<()>,
    shutdown_detached: AtomicBool,
    starting_client: AtomicU64,
    stopped_by: AtomicU64,
    held_by: Mutex<Option<Value>>,
    teardown: Mutex<()>,
    first_client_id: AtomicU64,
    modes: Mutex<Vec<String>>,
    models_it_can_serve: Vec<String>,
    external: Mutex<VecDeque<crate::mcp::ExternalCall>>,
    revocations: Mutex<VecDeque<crate::cli::ui::screen::Revocation>>,
    external_waiting: Mutex<HashMap<String, std::sync::mpsc::Sender<Value>>>,
    relay_limits: Mutex<HashMap<String, usize>>,
    scrollback: Mutex<Scrollback>,
    plain_scrollback: Mutex<Scrollback>,
    readouts: Mutex<Option<Value>>,
    asking: AtomicBool,
    input_waiting: AtomicBool,
    answer_awaited: AtomicBool,
    question: AtomicU64,
    answer_is_secret: AtomicBool,
    answer_needs: AtomicU8,
    a_canary_reported: AtomicBool,
    at_the_prompt: AtomicBool,
    chats_waiting: Mutex<VecDeque<crate::cli::ui::screen::ChatHeard>>,
    chats_taken: Mutex<HashMap<u64, ChatTaken>>,
    prompt_entries: AtomicU64,
}

#[derive(Clone)]
struct ChatTaken {
    at_the_prompt_entry: u64,
    refused: Option<String>,
}

const SETTLING_AFTER_A_KILL: Duration = Duration::from_secs(20);

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ChatNow {
    Waiting,
    Running,
    Refused(String),
    BackAtThePrompt,
    Gone,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ChatHanded {
    Queued(u64),
    NotHere,
    DrivenByAWake,
    Refused(String),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CanaryHeard {
    Woken,
    Resumed,
    NotResumed(String),
    Running,
    Ended,
}

enum ResumePickup {
    Resumed(String),
    AlreadyRunning(String),
}

impl ResumePickup {
    fn for_client(self) -> Result<String, String> {
        match self {
            Self::Resumed(id) => Ok(id),
            Self::AlreadyRunning(why) => Err(why),
        }
    }
}

#[derive(Debug)]
enum RestartReplay {
    Dispatched,
    NothingToDispatch,
}

#[derive(Clone)]
pub struct FirstTask {
    pub text: String,
    pub from_the_operator: bool,
}

const SESSIONS_RECORD_THEIR_DETACH_WITHIN: Duration = Duration::from_secs(3);

const DEFAULT_MAX_SESSIONS: usize = 10;

const EXPIRED_HELD_KEPT: Duration = Duration::from_secs(7 * 86_400);

pub const NO_MODEL_CONFIGURED: &str = "no model is configured for this session";

pub const SWITCHING_TO_AGENT: &str = "session detached to switch to agent ";

pub fn switching_to(reason: &str) -> Option<&str> {
    reason
        .strip_prefix(SWITCHING_TO_AGENT)
        .map(|named| named.trim_matches('`'))
        .filter(|named| !named.is_empty())
}

const CHILDREN_COUNT_TOWARD_SESSION_LIMIT: bool = true;

fn holds_a_slot(session: &Session) -> bool {
    !session.finished.load(Ordering::SeqCst) && session.state() != crate::session::state::State::Queued
}

fn idle_place_notice(inner: &Inner) -> String {
    let sessions = inner.sessions.lock().unwrap_or_else(|e| e.into_inner());
    let mut ids: Vec<_> = sessions.values().filter(|session| holds_a_slot(session) && session.state() == crate::session::state::State::WaitingUserInput && session.clients.lock().unwrap_or_else(|e| e.into_inner()).is_empty()).map(|session| session.id.clone()).collect();
    ids.sort();
    if ids.is_empty() { return String::new(); }
    format!(" Idle live sessions without a window still hold admission places and memory: {}. Attach to one to continue it, or deliberately free its place with {}.", ids.join(", "), ids.iter().map(|id| format!("resolute end {id}")).collect::<Vec<_>>().join("; "))
}

pub(crate) fn idle_places_under(home: &std::path::Path) -> String {
    let inner = daemon_registries().lock().unwrap_or_else(|e| e.into_inner()).get(home).and_then(|(inner, _, _)| inner.upgrade());
    inner.map(|inner| idle_place_notice(&inner)).unwrap_or_default()
}

const SCROLLBACK: usize = 256 * 1024;

#[derive(Default)]
struct Scrollback {
    bytes: VecDeque<u8>,
    trimmed: bool,
    discarding_line: bool,
}

impl Scrollback {
    fn retain_output(&mut self, incoming: &[u8]) {
        for byte in incoming {
            if self.discarding_line {
                if *byte == b'\n' { self.discarding_line = false; }
                continue;
            }
            self.bytes.push_back(*byte);
            if self.bytes.len() > SCROLLBACK {
                self.trimmed = true;
                match self.bytes.iter().position(|byte| *byte == b'\n') {
                    Some(end) => { self.bytes.drain(..=end); },
                    None => { self.bytes.clear(); self.discarding_line = true; },
                }
            }
        }
    }

    fn replay_output(&self, id: &str) -> Vec<u8> {
        let mut output = if self.trimmed {
            format!("Earlier output is not shown here; `resolute log {id}` has the whole session.\r\n").into_bytes()
        } else { Vec::new() };
        output.extend(self.bytes.iter().copied());
        output
    }
}

type ControlBookStamp = (u64, u64, u64, i64, i64, i64, i64, u32);

#[derive(Default)]
struct ControlBook {
    stamp: Option<ControlBookStamp>,
    levels: std::collections::HashMap<String, super::levels::Level>,
}

fn control_books() -> &'static Mutex<std::collections::HashMap<std::path::PathBuf, ControlBook>> {
    static BOOKS: std::sync::OnceLock<Mutex<std::collections::HashMap<std::path::PathBuf, ControlBook>>> = std::sync::OnceLock::new();
    BOOKS.get_or_init(Default::default)
}

fn control_level(sink: &dyn Sink, home: &std::path::Path) -> super::levels::Level {
    use std::os::unix::fs::MetadataExt;
    if !sink.asks_a_person() { return super::levels::Level::Read; }
    let Some(device) = sink.device() else { return sink.remote_level(home).unwrap_or(super::levels::Level::Admin); };
    let mut books = control_books().lock().unwrap_or_else(|error| error.into_inner());
    let saved = books.entry(home.to_path_buf()).or_default();
    match std::fs::metadata(super::devices::book_path(home)) {
        Ok(metadata) => {
            let stamp = (metadata.dev(), metadata.ino(), metadata.len(), metadata.mtime(), metadata.mtime_nsec(), metadata.ctime(), metadata.ctime_nsec(), metadata.mode());
            if saved.stamp != Some(stamp) {
                if let Ok(book) = super::devices::read_the_book(home) {
                    saved.levels = book.paired.into_iter().map(|row| (row.id.clone(), row.acting_level())).collect();
                }
                saved.stamp = Some(stamp);
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            saved.stamp = None;
            saved.levels.clear();
        }
        Err(_) => {}
    }
    saved.levels.get(&device).copied().unwrap_or(super::levels::Level::Read)
}

fn why_control_is_not_here(id: &str, client_id: u64, clients: &[Arc<Client>], home: &std::path::Path) -> String {
    if clients.iter().find(|client| client.id == client_id)
        .is_some_and(|client| control_level(client.sink.as_ref(), home) < super::levels::Level::Write) {
        return format!("This client may only watch session {id}, so it cannot hold interactive control or send input. The operator must use a device at Write or Admin to continue it.");
    }
    match clients.iter().find(|client| client.role() == Role::Interactive) {
        Some(holder) => {
            let who = match holder.device() {
                Some(device) => format!("device {device}"),
                None if holder.is_a_page() => "the page".to_string(),
                None if holder.view == View::Rendered => "the terminal".to_string(),
                None => "a program on this machine".to_string(),
            };
            format!("Another client holds interactive control of session {id}: {who}. This one receives its output and cannot send into it. The operator can detach the interactive client with `resolute detach {id}` from another shell to take it over.")
        }
        None => format!("No client holds interactive control of session {id}. This client only watches it; the operator must attach a client at Write or Admin to continue it."),
    }
}

fn an_enter_key(bytes: &[u8]) -> bool {
    matches!(bytes, b"\r" | b"\n" | b"\r\n")
}

fn who_took_it(client: &Client) -> &'static str {
    match in_control_kind(client) {
        "browser" => "The dashboard",
        "terminal" => "A terminal",
        _ => "A program on this machine",
    }
}

fn in_control_kind(client: &Client) -> &'static str {
    match (client.is_a_page(), client.view) {
        (true, _) => "browser",
        (false, View::Rendered) => "terminal",
        (false, View::Events) => "program",
    }
}

const PASTE_STARTS: &[u8] = b"\x1b[200~";

const PASTE_ENDS: &[u8] = b"\x1b[201~";

const PASTE_END_TEXT: &str = "\u{1b}[201~";

impl Session {
    pub fn state(&self) -> crate::session::state::State {
        *self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn stop_for_good(&self) {
        let _pair = self.stopping.lock().unwrap_or_else(|e| e.into_inner());
        self.turn_cancel.store(false, Ordering::SeqCst);
        self.killed.store(true, Ordering::SeqCst);
    }

    fn withdraw_for_shutdown(&self) -> bool {
        let _pair = self.stopping.lock().unwrap_or_else(|e| e.into_inner());
        if self.killed.load(Ordering::SeqCst) {
            return false;
        }
        self.shutdown_detached.store(true, Ordering::SeqCst);
        self.turn_cancel.store(false, Ordering::SeqCst);
        self.killed.store(true, Ordering::SeqCst);
        true
    }

    fn stopped_for_good(&self) -> bool {
        let _pair = self.stopping.lock().unwrap_or_else(|e| e.into_inner());
        self.killed.load(Ordering::SeqCst) && !self.turn_cancel.load(Ordering::SeqCst)
    }

    fn ctrl_c_stops_this_turn(&self, active: bool) {
        let _pair = self.stopping.lock().unwrap_or_else(|e| e.into_inner());
        if self.killed.load(Ordering::SeqCst) && !self.turn_cancel.load(Ordering::SeqCst) {
            return;
        }
        self.turn_cancel.store(active, Ordering::SeqCst);
        self.killed.store(active, Ordering::SeqCst);
    }

    fn the_turn_ctrl_c_stopped_is_over(&self) {
        let _pair = self.stopping.lock().unwrap_or_else(|e| e.into_inner());
        if self.turn_cancel.swap(false, Ordering::SeqCst) {
            self.killed.store(false, Ordering::SeqCst);
        }
    }

    fn the_next_turn_may_be_stopped_again(&self) {
        let stopper = self.stopped_by.swap(NO_FIRST_CLIENT, Ordering::SeqCst);
        if stopper != NO_FIRST_CLIENT {
            let _ = self.starting_client.compare_exchange(NO_FIRST_CLIENT, stopper, Ordering::SeqCst, Ordering::SeqCst);
        }
    }

    fn state_and_its_age(&self) -> (crate::session::state::State, Duration) {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let since = *self.state_since.lock().unwrap_or_else(|e| e.into_inner());
        (*state, since.elapsed())
    }

    fn mirror_state(&self, state: crate::session::state::State) {
        let held = self.state.lock().unwrap_or_else(|e| e.into_inner());
        *self.worked_to.lock().unwrap_or_else(|e| e.into_inner()) = Some(state);
        let detached = *held == crate::session::state::State::Detached;
        drop(held);
        if detached
            && self
                .clients
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty()
        {
            return;
        }
        self.set_state(state);
    }

    fn settle(&self) {
        let _held = self.state.lock().unwrap_or_else(|e| e.into_inner());
        self.finished.store(true, Ordering::SeqCst);
    }

    fn set_state(&self, state: crate::session::state::State) {
        let mut held = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if held.is_terminal() && !state.is_terminal() {
            return;
        }
        if *held == state {
            return;
        }
        *held = state;
        *self.state_since.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        self.broadcast_all(&ServerMessage::State {
            session_id: self.id.clone(),
            state: state.as_str().to_string(),
        });
        drop(held);
    }

    fn offer_control(&self, home: &std::path::Path, clients: &[Arc<Client>], state: crate::session::state::State, newly_attached: Option<u64>) -> Vec<Arc<Client>> {
        let mut changed = Vec::new();
        let drivable = self.headless_parent.is_none() && !state.is_terminal() && !self.finished.load(Ordering::SeqCst);
        if !drivable { return changed; }
        let levels: Vec<_> = clients.iter().map(|client| control_level(client.sink.as_ref(), home)).collect();
        for (client, level) in clients.iter().zip(&levels) {
            if client.role() == Role::Interactive && *level < super::levels::Level::Write {
                *client.role.lock().unwrap_or_else(|error| error.into_inner()) = Role::ReadOnly;
                client.told_it_cannot_type.store(false, Ordering::SeqCst);
                if newly_attached != Some(client.id) {
                    client.send(&ServerMessage::Attached { session_id: self.id.clone(), role: Role::ReadOnly, state: state.as_str().to_string() });
                    changed.push(Arc::clone(client));
                }
            }
        }
        if clients.iter().any(|client| client.role() == Role::Interactive) { return changed; }
        let next = clients.iter().zip(levels).enumerate()
            .filter(|(_, (_, level))| *level >= super::levels::Level::Write)
            .max_by_key(|(order, (_, level))| (*level, std::cmp::Reverse(*order)))
            .map(|(_, (client, _))| client);
        if let Some(next) = next {
            *next.role.lock().unwrap_or_else(|error| error.into_inner()) = Role::Interactive;
            next.told_it_cannot_type.store(false, Ordering::SeqCst);
            next.control_taken.store(false, Ordering::SeqCst);
            if newly_attached != Some(next.id) {
                next.send(&ServerMessage::Attached { session_id: self.id.clone(), role: Role::Interactive, state: state.as_str().to_string() });
                changed.push(Arc::clone(next));
            }
        }
        changed
    }

    fn broadcast_output(&self, bytes: &[u8]) {
        let clients = self.clients.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut scrollback = self.scrollback.lock().unwrap_or_else(|e| e.into_inner());
            scrollback.retain_output(bytes);
        }
        self.plain_scrollback.lock().unwrap_or_else(|error| error.into_inner()).retain_output(bytes);
        let message = ServerMessage::Output {
            session_id: self.id.clone(),
            bytes: bytes.to_vec(),
        };
        let plain = std::str::from_utf8(bytes).ok().map(|text| ServerMessage::Output {
            session_id: self.id.clone(), bytes: crate::cli::ui::palette::strip_ansi(text).into_bytes(),
        });
        for client in clients.iter() {
            if client.view == View::Rendered {
                client.send(if client.sink.tty().is_interactive() { &message } else { plain.as_ref().unwrap_or(&message) });
            }
        }
    }

    fn broadcast_transient_output(&self, bytes: &[u8]) {
        let message = ServerMessage::Output { session_id: self.id.clone(), bytes: bytes.to_vec() };
        for client in self.clients.lock().unwrap_or_else(|error| error.into_inner()).iter() {
            if client.view == View::Rendered && client.sink.tty().is_interactive() { client.send(&message); }
        }
    }

    fn broadcast_all(&self, message: &ServerMessage) {
        for client in self
            .clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
        {
            client.send(message);
        }
    }

    fn broadcast_event(&self, event: Value) {
        if self.a_step_back_from_where_it_ended(&event) {
            return;
        }
        let message = ServerMessage::Event {
            session_id: self.id.clone(),
            event,
        };
        for client in self
            .clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
        {
            if client.view == View::Events {
                client.send(&message);
            }
        }
    }

    fn a_step_back_from_where_it_ended(&self, event: &Value) -> bool {
        if event.get("type").and_then(Value::as_str) != Some("session_state_change") {
            return false;
        }
        let to = event
            .get("payload")
            .and_then(|payload| payload.get("to_state"))
            .and_then(Value::as_str)
            .and_then(crate::session::state::State::parse);
        let ended = self.state.lock().unwrap_or_else(|e| e.into_inner()).is_terminal();
        ended && to.is_some_and(|to| !to.is_terminal())
    }

    fn the_question_now(&self) -> (bool, Option<u64>, bool) {
        let _input = self.input.lock().unwrap_or_else(|e| e.into_inner());
        let asking = self.asking.load(Ordering::SeqCst);
        (asking, asking.then(|| self.question.load(Ordering::SeqCst)), self.answer_is_secret.load(Ordering::SeqCst))
    }

    fn push_live_input_from(&self, bytes: &[u8], principal: Option<(std::path::PathBuf, Arc<dyn Sink>)>, typed: bool) -> Result<(), String> {
        self.push_input_marked(bytes, principal, None, typed)
    }

    fn push_identified_input_from(&self, bytes: &[u8], principal: Option<(std::path::PathBuf, Arc<dyn Sink>)>, input_id: Option<&str>) -> Result<(), String> {
        self.push_input_marked(bytes, principal, input_id, false)
    }

    fn push_input_marked(&self, bytes: &[u8], principal: Option<(std::path::PathBuf, Arc<dyn Sink>)>, input_id: Option<&str>, typed: bool) -> Result<(), String> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.is_terminal() { return Err(format!("Session {} has ended. Start a new session with `resolute run`.", self.id)); }
        let mut input = self.input.lock().unwrap_or_else(|error| error.into_inner());
        let operator = principal.as_ref().map(|(_, sink)| sink.input_operator()).unwrap_or_else(crate::cli::operator_name);
        input.add_principal(principal);
        let from = input.received;
        input.extend_identified(bytes, operator, input_id.map(str::to_string).unwrap_or_else(new_input_id));
        if typed && input.received > from {
            let to = input.received;
            input.typed_ranges.push_back((from, to));
        }
        self.ready.notify_all();
        Ok(())
    }

    fn push_input(&self, bytes: &[u8]) {
        let mut input = self.input.lock().unwrap_or_else(|e| e.into_inner());
        input.extend_from(bytes, crate::cli::operator_name());
        self.ready.notify_all();
    }

    fn push_external(&self, call: crate::mcp::ExternalCall, reply: std::sync::mpsc::Sender<Value>) {
        self.external_waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(call.call_id.clone(), reply);
        self.external
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(call);
        let _guard = self.input.lock().unwrap_or_else(|e| e.into_inner());
        self.ready.notify_all();
    }

    fn hear_a_canary(&self) {
        self.a_canary_reported.store(true, Ordering::SeqCst);
        let _guard = self.input.lock().unwrap_or_else(|e| e.into_inner());
        self.ready.notify_all();
    }

    fn a_canary_may_wake(&self) -> bool {
        self.a_canary_reported.load(Ordering::SeqCst) && self.at_the_prompt.load(Ordering::SeqCst) && !self.asking.load(Ordering::SeqCst)
    }

    fn hear_a_chat(&self, said: &str, via: Option<crate::agents::connector::Platform>) -> u64 {
        let ticket = CHAT_TICKETS.fetch_add(1, Ordering::SeqCst) + 1;
        self.chats_waiting.lock().unwrap_or_else(|e| e.into_inner()).push_back((ticket, said.to_string(), via));
        let _guard = self.input.lock().unwrap_or_else(|e| e.into_inner());
        self.ready.notify_all();
        ticket
    }

    fn a_chat_may_wake(&self) -> bool {
        !self.chats_waiting.lock().unwrap_or_else(|e| e.into_inner()).is_empty() && self.at_the_prompt.load(Ordering::SeqCst) && !self.asking.load(Ordering::SeqCst)
    }

    fn has_external(&self) -> bool {
        !self
            .external
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }

    fn settle_external(&self, payload: &Value) {
        let Some(call_id) = payload.get("call_id").and_then(Value::as_str) else {
            return;
        };
        let waiter = self
            .external_waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(call_id);
        let limit = self
            .relay_limits
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(call_id)
            .unwrap_or(crate::mcp::broker::RELAY_RESULT_LIMIT_BYTES);
        if let Some(waiter) = waiter {
            let _ = waiter.send(relay_size_limited(payload, limit));
        }
    }

    fn abandon_external(&self) {
        let waiters: Vec<_> = self
            .external_waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
            .collect();
        for (call_id, waiter) in waiters {
            let _ = waiter.send(json!({
                "call_id": call_id,
                "success": false,
                "error": "The session ended before this call was executed.",
            }));
        }
    }

    fn close_input(&self) {
        let mut input = self.input.lock().unwrap_or_else(|e| e.into_inner());
        input.closed = true;
        self.ready.notify_all();
    }

    pub fn age_secs(&self) -> u64 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs() as i64);
        (now - self.began_epoch).max(0) as u64
    }

    pub fn turns(&self) -> u64 {
        self.turns.load(Ordering::SeqCst)
    }

    pub fn chosen_model(&self) -> String {
        self.model.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn follow_the_model(&self, event: &crate::events::Event) -> bool {
        let mut model_held = self.model.lock().unwrap_or_else(|e| e.into_inner());
        let mut fell_back_held = self.fell_back_to.lock().unwrap_or_else(|e| e.into_inner());
        let mut model = Some(model_held.clone());
        let moved = crate::session::chosen::follow_the_serving_model(&mut model, &mut fell_back_held, event);
        if let Some(model) = model {
            *model_held = model;
        }
        moved
    }

    pub fn tools_offered(&self) -> Option<Vec<String>> {
        self.offered
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn modes(&self) -> Vec<String> {
        self.modes.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn row(&self) -> Value {
        let offered = self.tools_offered();
        let count = offered.as_ref().map(|names| Value::from(names.len())).unwrap_or(Value::Null);
        let (model, fell_back_to) = {
            let model = self.model.lock().unwrap_or_else(|e| e.into_inner());
            let fallback = self.fell_back_to.lock().unwrap_or_else(|e| e.into_inner());
            (model.clone(), fallback.clone())
        };
        let (state, age) = self.state_and_its_age();
        let asking = self.asking.load(Ordering::SeqCst);
        let (turn_failed, backend_unreached) = self.last_turn.failed_and_unreached();
        json!({
            "session_id": self.id,
            "state": state.as_str(),
            "state_said": state.as_it_stands(),
            "state_secs": age.as_secs(),
            "model": model,
            "fell_back_to": fell_back_to,
            "model_said": crate::session::chosen::model_said(&model, fell_back_to.as_deref()),
            "project": self.project_path,
            "turns": self.turns(),
            "turn_failed": turn_failed,
            "backend_unreached": backend_unreached,
            "model_error": self.model_error,
            "can_serve": self.models_it_can_serve,
            "tool_list": offered.map(Value::from).unwrap_or(Value::Null),
            "tool_count": count,
            "mcp_tools": mcp_tools_said(self.mcp_offered.lock().unwrap_or_else(|e| e.into_inner()).as_deref()),
            "age_sec": self.age_secs(),
            "worker_running": !self.finished.load(Ordering::SeqCst),
            "asking": asking,
            "waiting_on_question": asking || state == crate::session::state::State::WaitingPermission,
            "clients": self.clients.lock().unwrap_or_else(|e| e.into_inner()).len(),
            "modes": self.modes(),
            "held_by": self.held_by.lock().unwrap_or_else(|e| e.into_inner()).clone(),
            "parent_session": self.headless_parent,
        })
    }
}

fn mcp_tools_said(published: Option<&[crate::session::turn::McpToolCount]>) -> Value {
    published.map_or(Value::Null, |servers| servers.iter().map(|held| json!({"server": held.server, "offered": held.offered, "loaded": held.loaded})).collect())
}

pub struct OfferedTools(pub Arc<Session>);

impl crate::session::turn::ToolSurfaceSink for OfferedTools {
    fn publish(&self, tools: &[String]) {
        *self.0.offered.lock().unwrap_or_else(|e| e.into_inner()) = Some(tools.to_vec());
    }

    fn publish_mcp(&self, servers: &[crate::session::turn::McpToolCount]) {
        *self.0.mcp_offered.lock().unwrap_or_else(|e| e.into_inner()) = Some(servers.to_vec());
    }
}

struct EarlyInput {
    identities: VecDeque<(usize, String)>,
    input_id: String,
    bytes: VecDeque<u8>,
    origins: VecDeque<(usize, String)>,
    partial_origins: Vec<String>,
    last_origin: String,
}

pub struct SocketIo {
    input_id: String,
    session: Arc<Session>,
    input_origins: Vec<String>,
    last_origin: String,
    operator: String,
    early_input: Vec<EarlyInput>,
    last_read_typed: bool,
    turn_admission: Option<Admission>,
    chat_in_hand: Option<u64>,
}

impl SocketIo {
    fn finish_input_origin(&mut self) {
        self.operator = if self.input_origins.is_empty() { self.last_origin.clone() } else { self.input_origins.join(", ") };
    }
    pub fn new(session: Arc<Session>) -> SocketIo {
        SocketIo { input_id: new_input_id(), session, input_origins: Vec::new(), last_origin: crate::cli::operator_name(), operator: crate::cli::operator_name(), early_input: Vec::new(), last_read_typed: false, turn_admission: None, chat_in_hand: None }
    }

    fn a_revocation_may_interrupt(&self) -> bool {
        use crate::cli::ui::screen::Io;
        self.has_revocations() && !self.session.asking.load(Ordering::SeqCst)
    }

    fn a_read_would_return(&self, input: &Input) -> bool {
        !input.queue.is_empty()
            || self.a_revocation_may_interrupt()
            || self.session.has_external()
            || self.session.a_canary_may_wake()
            || self.session.a_chat_may_wake()
            || input.closed

    }
}

struct InputWait(Arc<Session>);

impl Drop for InputWait {
    fn drop(&mut self) {
        if self.0.input_waiting.swap(false, Ordering::SeqCst) {
            self.0.broadcast_all(&ServerMessage::Changed { session_id: self.0.id.clone() });
        }
    }
}

impl crate::cli::ui::screen::Io for SocketIo {
    fn input_operator(&self) -> String { self.operator.clone() }
    fn typed_line_finished(&mut self) { self.input_origins.clear(); }
    fn restores_early_input(&self) -> bool { true }
    fn answer_arming(&self) -> std::time::Duration { crate::cli::ui::screen::ANSWER_ARMING }
    fn last_read_was_typed(&self) -> bool { self.last_read_typed }
    fn put_back_early_input(&mut self) {
        let Some(mut early) = self.early_input.pop() else { return; };
        let mut input = self.session.input.lock().unwrap_or_else(|error| error.into_inner());
        input.drop_the_unread_secret();
        input.consumed = input.consumed.saturating_sub(early.bytes.len() as u64);
        early.bytes.extend(std::mem::take(&mut input.queue));
        early.origins.extend(std::mem::take(&mut input.origins));
        early.identities.extend(std::mem::take(&mut input.identities));
        input.identities = early.identities;
        self.input_id = early.input_id;
        input.queue = early.bytes;
        input.origins = early.origins;
        self.input_origins = early.partial_origins;
        self.last_origin = early.last_origin;
    }
    fn authorize_typed_line(&mut self, text: &str, menu: &crate::cli::ui::statusbar::Menu, modes: &[crate::modes::package::ModePackage], more_keys: bool) -> Result<(), String> {
        let principals = {
            let mut input = self.session.input.lock().unwrap_or_else(|error| error.into_inner());
            if more_keys || !input.queue.is_empty() { input.remote_principals.clone() } else { std::mem::take(&mut input.remote_principals) }
        };
        if let Some(message) = Input::refusal(&principals, |_| super::levels::typed_line_needs(text, menu, modes), text.split_whitespace().next().unwrap_or("input")) {
            self.session.broadcast_all(&ServerMessage::SessionNotice { session_id: self.session.id.clone(), message: message.clone() });
            return Err(message);
        }
        self.finish_input_origin();
        Ok(())
    }

    fn an_editor_reaches_the_operator(&self) -> bool {
        false
    }

    fn authorize_answer(&mut self, more_keys: bool) -> bool {
        let principals = {
            let mut input = self.session.input.lock().unwrap_or_else(|error| error.into_inner());
            if more_keys || !input.queue.is_empty() || self.early_input.iter().any(|early| !early.bytes.is_empty()) { input.remote_principals.clone() } else { std::mem::take(&mut input.remote_principals) }
        };
        let needed = if self.session.answer_needs.load(Ordering::SeqCst) == super::levels::Level::Admin as u8 { super::levels::Level::Admin } else { super::levels::Level::Write };
        if let Some(message) = Input::refusal(&principals, |_| needed, "answering this question") {
            self.session.broadcast_all(&ServerMessage::SessionNotice { session_id: self.session.id.clone(), message });
            return false;
        }
        self.finish_input_origin();
        self.input_origins.clear();
        true
    }

    fn answer_needs(&mut self, level: super::levels::Level) {
        self.session.answer_needs.store(level as u8, Ordering::SeqCst);
    }

    fn asking(&mut self, waiting: bool) {
        let mut input = self.session.input.lock().unwrap_or_else(|e| e.into_inner());
        if waiting && !self.session.asking.load(Ordering::SeqCst) {
            self.session.question.fetch_add(1, Ordering::SeqCst);
        }
        let moved = self.session.asking.swap(waiting, Ordering::SeqCst) != waiting;
        if !waiting {
            self.session.answer_awaited.store(false, Ordering::SeqCst);
        }
        match waiting {
            true => input.secret_answer = None,
            false => input.drop_the_unread_secret(),
        }
        drop(input);
        if moved {
            self.session.broadcast_all(&ServerMessage::Changed {
                session_id: self.session.id.clone(),
            });
        }
    }

    fn asking_for_a_secret(&mut self, secret: bool) {
        let _input = self.session.input.lock().unwrap_or_else(|e| e.into_inner());
        self.session.answer_is_secret.store(secret, Ordering::SeqCst);
    }

    fn terminal_preamble(&mut self, bytes: &[u8]) {
        *self.session.terminal_preamble.lock().unwrap_or_else(|error| error.into_inner()) = bytes.to_vec();
    }

    fn readouts(&mut self, readouts: &crate::cli::ui::statusbar::Readouts) {
        let now = Some(json!({
            "context_used": readouts.context_used,
            "context_estimated": readouts.context_estimated,
            "context_total": readouts.context_total,
            "cost": readouts.session_cost_shown(),
            "cost_shown": crate::cli::ui::cost::Display::from_reported(readouts.session_cost_shown(), readouts.self_hosted)
            .text(),
            "token_rate": readouts.token_rate.as_ref().map(crate::cli::ui::statusbar::TokenRate::rate_readout),
        }));
        let moved = {
            let mut held = self.session.readouts.lock().unwrap_or_else(|e| e.into_inner());
            let moved = *held != now;
            *held = now;
            moved
        };
        if moved {
            self.session.broadcast_all(&ServerMessage::Changed {
                session_id: self.session.id.clone(),
            });
        }
    }

    fn streamed_text(&mut self, text: &str, reset: bool) {
        let frame = ServerMessage::TextDelta { session_id: self.session.id.clone(), text: text.to_string(), reset };
        for client in self.session.clients.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            if client.view == View::Events { client.send(&frame); }
        }
    }

    fn said_to_the_operator(&mut self, plain: &str) {
        self.said_with_kind(plain, None);
    }

    fn said_with_kind(&mut self, plain: &str, kind: Option<&str>) {
        let (asking, _, secret) = self.session.the_question_now();
        let message = ServerMessage::Said {
            input_id: (kind == Some("input_not_sent")).then(|| self.input_id.clone()),
            session_id: self.session.id.clone(),
            text: plain.to_string(),
            kind: kind.map(str::to_string),
            answer_is_secret: asking && secret,
        };
        for client in self.session.clients.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            if client.view == View::Events {
                client.send(&message);
            }
        }
    }

    fn typed_before_the_question(&mut self) -> Vec<u8> {
        let mut input = self.session.input.lock().unwrap_or_else(|error| error.into_inner());
        let bytes = std::mem::take(&mut input.queue);
        input.consumed += bytes.len() as u64;
        let early = bytes.iter().copied().collect();
        self.early_input.push(EarlyInput {
            identities: std::mem::take(&mut input.identities),
            input_id: self.input_id.clone(),
            bytes,
            origins: std::mem::take(&mut input.origins),
            partial_origins: std::mem::take(&mut self.input_origins),
            last_origin: self.last_origin.clone(),
        });
        early
    }

    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let _waiting = InputWait(Arc::clone(&self.session));
        let mut input = self.session.input.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if !input.queue.is_empty() {
                if self.turn_admission.is_none() {
                    drop(input);
                    self.turn_admission = registry_of_this_worker().map(|registry| registry.admit());
                    input = self.session.input.lock().unwrap_or_else(|why| why.into_inner());
                    if input.queue.is_empty() { continue; }
                }
                if self.session.asking.load(Ordering::SeqCst) {
                    let needed = if self.session.answer_needs.load(Ordering::SeqCst) == super::levels::Level::Admin as u8 { super::levels::Level::Admin } else { super::levels::Level::Write };
                    if let Some(message) = Input::refusal(&input.remote_principals, |_| needed, "answering this question") {
                        let refused = input.queue.len() as u64;
                        input.consumed += refused;
                        input.queue.clear();
                        input.identities.clear();
                        input.origins.clear();
                        self.input_origins.clear();
                        input.secret_answer = None;
                        input.remote_principals.clear();
                        drop(input);
                        self.session.broadcast_all(&ServerMessage::SessionNotice { session_id: self.session.id.clone(), message });
                        self.turn_admission = None;
                        input = self.session.input.lock().unwrap_or_else(|error| error.into_inner());
                        continue;
                    }
                }
                let segment = input.origins.front().map(|(length, _)| *length).unwrap_or(input.queue.len());
                let line = input.queue.iter().position(|byte| *byte == b'\r' || *byte == b'\n').map(|at| at + 1).unwrap_or(input.queue.len());
                let identity_bytes = input.identities.front().map(|(length, _)| *length).unwrap_or(input.queue.len());
                let take = input.queue.len().min(buf.len()).min(segment).min(line).min(identity_bytes);
                let at = input.consumed;
                self.last_read_typed = input.typed_ranges.iter().any(|(from, to)| (*from..*to).contains(&at));
                self.input_id = input.consume_identity(take);
                for origin in input.consume_origins(take) {
                    self.last_origin = origin.clone();
                    if !self.input_origins.contains(&origin) { self.input_origins.push(origin); }
                }
                for slot in buf.iter_mut().take(take) {
                    *slot = input.queue.pop_front().unwrap_or(0);
                }
                input.consumed += take as u64;
                let consumed = input.consumed;
                input.typed_ranges.retain(|(_, to)| *to > consumed);
                self.session.answer_awaited.store(false, Ordering::SeqCst);
                let woke = self.session.input_waiting.swap(false, Ordering::SeqCst);
                drop(input);
                if woke {
                    self.session.broadcast_all(&ServerMessage::Changed { session_id: self.session.id.clone() });
                }
                return Ok(take);
            }
            if self.a_revocation_may_interrupt() {
                return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "a session grant revocation is waiting"));
            }
            if self.session.has_external() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "an MCP client submitted a tool call",
                ));
            }
            if self.session.a_canary_may_wake() {
                return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "a canary reported"));
            }
            if self.session.a_chat_may_wake() {
                return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "a chat message arrived"));
            }
            if input.closed {
                return Ok(0);
            }
            if !self.session.input_waiting.swap(true, Ordering::SeqCst) {
                self.session.broadcast_all(&ServerMessage::Changed { session_id: self.session.id.clone() });
            }
            input = self
                .session
                .ready
                .wait(input)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    fn observe_turn_outcome(&mut self, failed: bool, backend_unreached: bool) {
        self.session.last_turn.hold_outcome(failed, backend_unreached);
    }

    fn ctrl_c_stops_the_turn(&mut self, on: bool) {
        self.session.the_turn_ctrl_c_stopped_is_over();
        if on {
            self.session.the_next_turn_may_be_stopped_again();
        }
    }

    fn has_operator(&self) -> bool {
        !self
            .session
            .clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }

    fn limit_relay_result(&mut self, call_id: &str, bytes: usize) {
        self.session
            .relay_limits
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(call_id.to_string(), bytes);
    }

    fn settle_control(&mut self, call_id: &str, payload: serde_json::Value) {
        let mut payload = payload;
        if let Some(object) = payload.as_object_mut() {
            object.insert("call_id".into(), json!(call_id));
        }
        self.session.settle_external(&payload);
    }

    fn at_the_prompt(&mut self, waiting: bool) {
        if waiting { self.session.prompt_entries.fetch_add(1, Ordering::SeqCst); }
        self.session.at_the_prompt.store(waiting, Ordering::SeqCst);
        if waiting { self.turn_admission = None; }
    }

    fn take_a_canary_report(&mut self) -> bool {
        if self.session.a_canary_reported.load(Ordering::SeqCst) && self.turn_admission.is_none() {
            self.turn_admission = registry_of_this_worker().map(|registry| registry.admit());
        }
        self.session.a_canary_reported.swap(false, Ordering::SeqCst)
    }

    fn take_a_chat(&mut self) -> Option<crate::cli::ui::screen::ChatHeard> {
        if !self.session.a_chat_may_wake() { return None; }
        if self.turn_admission.is_none() {
            self.turn_admission = registry_of_this_worker().map(|registry| registry.admit());
        }
        let mut waiting = self.session.chats_waiting.lock().unwrap_or_else(|e| e.into_inner());
        let ticket = waiting.front().map(|(ticket, _, _)| *ticket)?;
        let entry = self.session.prompt_entries.load(Ordering::SeqCst);
        self.session.chats_taken.lock().unwrap_or_else(|e| e.into_inner()).insert(ticket, ChatTaken { at_the_prompt_entry: entry, refused: None });
        let (_, said, via) = waiting.pop_front()?;
        drop(waiting);
        self.chat_in_hand = Some(ticket);
        Some((ticket, said, via))
    }

    fn refuse_the_chat(&mut self, why: &str) {
        let Some(ticket) = self.chat_in_hand.take() else { return };
        if let Some(taken) = self.session.chats_taken.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&ticket) {
            taken.refused = Some(why.to_string());
        }
    }

    fn take_external(&mut self) -> Option<crate::mcp::ExternalCall> {
        if self.session.has_external() && self.turn_admission.is_none() {
            self.turn_admission = registry_of_this_worker().map(|registry| registry.admit());
        }
        self.session
            .external
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
    }

    fn input_is_queued(&self) -> bool {
        !self.session.input.lock().unwrap_or_else(|e| e.into_inner()).queue.is_empty()
    }

    fn has_revocations(&self) -> bool {
        !self.session.revocations.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
    }

    fn take_revocations(&mut self) -> Vec<crate::cli::ui::screen::Revocation> {
        self.session
            .revocations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect()
    }

    fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        if let Some(why) = self.session.unanswered.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, why.clone()));
        }
        self.session.broadcast_output(bytes);
        Ok(())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }

    fn size(&self) -> crate::cli::ui::term::Size {
        let (cols, rows) = *self.session.size.lock().unwrap_or_else(|e| e.into_inner());
        crate::cli::ui::term::Size {
            width: cols as usize,
            height: rows as usize,
        }
    }

    fn tty(&self) -> crate::cli::ui::term::Tty {
        if self.session.clients.lock().unwrap_or_else(|error| error.into_inner()).iter()
            .any(|client| client.view == View::Rendered && client.sink.tty().is_interactive()) {
            crate::cli::ui::term::Tty::Interactive
        } else { crate::cli::ui::term::Tty::Piped }
    }

    fn changing_tty(&self) -> Option<crate::cli::ui::term::Tty> { Some(self.tty()) }

    fn write_layout(&mut self, logical: &[u8], rendered: &[u8]) -> std::io::Result<()> {
        if let Some(why) = self.session.unanswered.lock().unwrap_or_else(|error| error.into_inner()).as_ref() {
            return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, why.clone()));
        }
        let clients = self.session.clients.lock().unwrap_or_else(|error| error.into_inner());
        self.session.scrollback.lock().unwrap_or_else(|error| error.into_inner()).retain_output(rendered);
        self.session.plain_scrollback.lock().unwrap_or_else(|error| error.into_inner()).retain_output(logical);
        let plain = crate::cli::ui::palette::strip_ansi(&String::from_utf8_lossy(logical)).into_bytes();
        for client in clients.iter().filter(|client| client.view == View::Rendered) {
            let bytes = if client.sink.tty().is_interactive() { rendered.to_vec() } else { plain.clone() };
            client.send(&ServerMessage::Output { session_id: self.session.id.clone(), bytes });
        }
        Ok(())
    }

    fn write_plain(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        if let Some(why) = self.session.unanswered.lock().unwrap_or_else(|error| error.into_inner()).as_ref() {
            return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, why.clone()));
        }
        let text = String::from_utf8_lossy(bytes);
        let plain = crate::cli::ui::palette::strip_ansi(&text).into_bytes();
        let clients = self.session.clients.lock().unwrap_or_else(|error| error.into_inner());
        self.session.scrollback.lock().unwrap_or_else(|error| error.into_inner()).retain_output(&plain);
        self.session.plain_scrollback.lock().unwrap_or_else(|error| error.into_inner()).retain_output(&plain);
        let message = ServerMessage::Output { session_id: self.session.id.clone(), bytes: plain };
        for client in clients.iter() {
            if client.view == View::Rendered && !client.sink.tty().is_interactive() { client.send(&message); }
        }
        Ok(())
    }

    fn streams_text(&self) -> bool {
        self.session.clients.lock().unwrap_or_else(|error| error.into_inner()).iter().any(|client| client.view == View::Events)
    }

    fn write_transient(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        if let Some(why) = self.session.unanswered.lock().unwrap_or_else(|error| error.into_inner()).as_ref() {
            return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, why.clone()));
        }
        self.session.broadcast_transient_output(bytes);
        Ok(())
    }

    fn poll(&mut self, timeout_ms: u64) -> bool {
        let input = self.session.input.lock().unwrap_or_else(|e| e.into_inner());
        if self.a_read_would_return(&input) {
            return true;
        }
        if self.session.asking.load(Ordering::SeqCst) && !self.session.answer_awaited.swap(true, Ordering::SeqCst) {
            self.session.broadcast_all(&ServerMessage::Changed { session_id: self.session.id.clone() });
        }
        let (input, _) = self
            .session
            .ready
            .wait_timeout(input, Duration::from_millis(timeout_ms))
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.a_read_would_return(&input)
    }
}

const NO_FIRST_CLIENT: u64 = u64::MAX;

#[cfg(test)]
type BeforePreparation = Arc<dyn Fn(&std::path::Path) + Send + Sync>;

#[derive(Default)]
struct AdmissionState {
    restarting: bool,
    entering: usize,
}

pub(crate) struct Admission {
    inner: Arc<Inner>,
}

impl Drop for Admission {
    fn drop(&mut self) {
        let mut state = self.inner.admission.lock().unwrap_or_else(|why| why.into_inner());
        state.entering -= 1;
        self.inner.admission_changed.notify_all();
    }
}

struct HeldPrincipal {
    device: Option<String>,
    level: Option<String>,
    operator: String,
}

impl HeldPrincipal {
    fn capture(sink: &dyn Sink, home: &std::path::Path) -> Self {
        Self { device: sink.device(), level: sink.remote_level(home).map(|level| level.as_str().to_string()), operator: sink.input_operator() }
    }
}

impl Sink for HeldPrincipal {
    fn send(&self, _: &ServerMessage) {}
    fn device(&self) -> Option<String> { self.device.clone() }
    fn asks_a_person(&self) -> bool { false }
    fn input_operator(&self) -> String { self.operator.clone() }
    fn remote_level(&self, home: &std::path::Path) -> Option<super::levels::Level> {
        let saved = self.level.as_deref().and_then(super::levels::Level::parse)?;
        Some(self.device.as_deref().map(|device| super::devices::level_of(home, device).unwrap_or(super::levels::Level::Read).min(saved)).unwrap_or(saved))
    }
    fn admission_refusal(&self, home: &std::path::Path) -> Option<String> {
        (self.level.is_some() && super::devices::locked_down(home)).then(|| super::devices::LOCKED_DOWN.to_string())
    }
}

enum HeldRequest {
    AgentCron { agent: String, cwd: std::path::PathBuf, expression: String, at: String },
    Automation { store: std::path::PathBuf, results: std::path::PathBuf, project: String, id: i64, epoch: i64, on_request: bool },
    Start { project: String, resume: Option<String>, model: Option<String>, asked: crate::daemon::protocol::Asked, first_task: Option<FirstTask>, task: Option<String>, principal: Option<HeldPrincipal> },
    Input { session: String, text: String, input_id: Option<String>, principal: Option<HeldPrincipal> },
    Keys { session: String, bytes: Vec<u8>, typed: bool, principal: Option<HeldPrincipal> },
}

impl HeldPrincipal {
    fn to_json(&self) -> Value { json!({"device": self.device, "level": self.level, "operator": self.operator}) }
    fn from_json(value: &Value) -> Option<Self> {
        value.as_object()?;
        let device = if value["device"].is_null() { None } else { Some(value["device"].as_str()?.to_string()) };
        let level = if value["level"].is_null() { None } else {
            let level = value["level"].as_str()?;
            super::levels::Level::parse(level)?;
            Some(level.to_string())
        };
        if device.is_some() && level.is_none() { return None; }
        Some(Self { device, level, operator: value["operator"].as_str()?.to_string() })
    }
}

impl HeldRequest {
    fn to_json(&self) -> Value {
        match self {
            Self::AgentCron { agent, cwd, expression, at } => json!({"kind": "agent_cron", "agent": agent, "cwd": cwd, "expression": expression, "at": at}),
            Self::Automation { store, results, project, id, epoch, on_request } => json!({"kind": "automation", "store": store, "results": results, "project": project, "id": id, "epoch": epoch, "on_request": on_request}),
            Self::Start { project, resume, model, asked, first_task, task, principal } => json!({"kind": "start", "request": super::protocol::ClientMessage::SessionStart { project_path: project.clone(), resume: resume.clone(), model: model.clone().unwrap_or_default(), asked: asked.clone(), detach: true, task: task.clone() }.to_json(), "first_task": first_task.as_ref().map(|task| json!({"text": task.text, "operator": task.from_the_operator})), "principal": principal.as_ref().map(HeldPrincipal::to_json)}),
            Self::Input { session, text, input_id, principal } => json!({"kind": "input", "session": session, "text": text, "input_id": input_id, "principal": principal.as_ref().map(HeldPrincipal::to_json)}),
            Self::Keys { session, bytes, typed, principal } => json!({"kind": "keys", "session": session, "bytes": super::protocol::to_hex(bytes), "typed": typed, "principal": principal.as_ref().map(HeldPrincipal::to_json)}),
        }
    }
    fn from_json(value: Value) -> Result<Self, String> {
        let text = |key: &str| value[key].as_str().map(str::to_string).ok_or_else(|| format!("The held request has no {key}"));
        let principal = if value["principal"].is_null() { None } else { Some(HeldPrincipal::from_json(&value["principal"]).ok_or("The held principal cannot be read")?) };
        match text("kind")?.as_str() {
            "agent_cron" => Ok(Self::AgentCron { agent: text("agent")?, cwd: text("cwd")?.into(), expression: text("expression")?, at: text("at")? }),
            "automation" => Ok(Self::Automation { store: text("store")?.into(), results: text("results")?.into(), project: text("project")?, id: value["id"].as_i64().ok_or("The held automation has no id")?, epoch: value["epoch"].as_i64().ok_or("The held automation has no time")?, on_request: value["on_request"].as_bool().ok_or("The held automation has no trigger")? }),
            "start" => {
                let super::protocol::ClientMessage::SessionStart { project_path, model, asked, task, resume, .. } = super::protocol::ClientMessage::parse(&value["request"].to_string())? else { return Err("The held start has the wrong request type".into()); };
                let first_task = if value["first_task"].is_null() { None } else { Some(FirstTask { text: value["first_task"]["text"].as_str().ok_or("The held first task has no text")?.to_string(), from_the_operator: value["first_task"]["operator"].as_bool().ok_or("The held first task has no origin")? }) };
                Ok(Self::Start { project: project_path, model: (!model.is_empty()).then_some(model), asked, task, resume, first_task, principal })
            }
            "input" => Ok(Self::Input { session: text("session")?, text: text("text")?, input_id: value["input_id"].as_str().map(str::to_string), principal }),
            "keys" => Ok(Self::Keys { session: text("session")?, bytes: super::protocol::from_hex(&text("bytes")?)?, typed: value["typed"].as_bool().ok_or("The held keys have no input type")?, principal }),
            _ => Err("The held request kind is not recognized".into()),
        }
    }
}

#[derive(Default)]
struct Inner {
    broker: Broker,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    agent_workers: Mutex<std::collections::HashSet<String>>,
    picking_up: Mutex<HashMap<String, std::sync::Weak<Mutex<()>>>>,
    admission: Mutex<AdmissionState>,
    admission_changed: Condvar,
    being_prepared: Mutex<(usize, std::collections::HashSet<String>)>,
    #[cfg(test)]
    before_preparation: Mutex<Option<BeforePreparation>>,
    waiting_for_a_slot: Mutex<VecDeque<String>>,
    preparing_since: Mutex<HashMap<String, Instant>>,
    detached: Mutex<Vec<String>>,
    next_client_id: AtomicU64,
    elicit_to: Mutex<Option<Arc<dyn crate::mcp::elicitation::Route>>>,
    page_lists: Mutex<Vec<std::sync::Weak<super::browser::Outbox>>>,
    settings_being_written: Mutex<Option<u64>>,
    asked_of: Mutex<HashMap<(String, String), Asked>>,
    boards: Mutex<Vec<std::path::PathBuf>>,
    listed_projects: Mutex<Option<(ListedKey, Arc<ListedProjects>)>>,
    started: std::sync::OnceLock<Instant>,
    recovery_notice: Mutex<Option<String>>,
    restart_notices: Mutex<Vec<String>>,
    held_out: Mutex<Vec<String>>,
    held_out_stores: Mutex<Vec<(crate::storage::stores::Store, String, crate::storage::perms::Policy)>>,
    stopping: Arc<AtomicBool>,
    disk: super::space::Watch,
}

type HeldDaemon = (std::sync::Weak<Inner>, usize, super::state::Lifecycle);

type ListedProjects = Vec<(std::path::PathBuf, Option<std::path::PathBuf>)>;

type ListedKey = ([Option<(std::time::SystemTime, u64)>; 3], Option<std::time::SystemTime>, usize, Vec<(std::path::PathBuf, Option<(std::time::SystemTime, u64)>)>);

#[cfg(test)]
thread_local! {
    static PROJECT_LISTS_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
fn daemon_registries() -> &'static Mutex<HashMap<std::path::PathBuf, HeldDaemon>> {
    static HELD: std::sync::OnceLock<Mutex<HashMap<std::path::PathBuf, HeldDaemon>>> = std::sync::OnceLock::new();
    HELD.get_or_init(|| Mutex::new(HashMap::new()))
}

struct TellTheClients {
    sessions: std::sync::Weak<Inner>,
    home: std::path::PathBuf,
    moves_after: Duration,
}

pub const A_QUESTION_MOVES_AFTER: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    pub wanted: Option<String>,
    pub device: Option<String>,
}

impl Asked {
    fn shows_to(&self, device: &str) -> bool {
        self.wanted.as_deref() == Some(device) || self.device.as_deref() == Some(device)
    }

    fn moved_when_raised(&self) -> bool {
        self.device.is_some() && self.device != self.wanted
    }
}

pub enum Waiting {
    Permission(super::perm::Pending),
    Canary(super::canaries::OwnerAlert),
}

impl Waiting {
    pub fn as_a_waiting_item(&self) -> Value {
        match self {
            Waiting::Permission(pending) => json!({
                "kind": "permission",
                "session_id": pending.session_id,
                "request": pending.to_message().to_json(),
            }),
            Waiting::Canary(alert) => json!({
                "kind": "canary",
                "session_id": alert.session_id,
                "canary_id": alert.canary_id,
                "name": alert.name,
                "job": alert.job,
                "at": alert.at,
                "alert": alert.alert,
                "alert_value": alert.alert_value,
                "more": alert.more,
                "what_to_do": super::canaries::WHAT_TO_DO,
            }),
        }
    }

    fn told_in_a_terminal(&self) -> String {
        match self {
            Waiting::Permission(pending) => {
                let said = if pending.facts.is_empty() { crate::cli::ui::sanitize::for_approval(&pending.summary) } else { pending.facts.join("\r\n") };
                format!(
                    "\r\nSession {id} is waiting for an answer and nothing is attached to it:\r\n{said}\r\nAnswer it with `resolute session approve {id} <yes|no|session|always|folder> --call {call}`, or attach to it.\r\n",
                    id = pending.session_id,
                    call = pending.call_id,
                )
            }
            Waiting::Canary(alert) => {
                let clean = crate::cli::ui::sanitize::strip_control;
                let job = alert.job.as_deref().map(|job| format!(" for job {}", clean(job))).unwrap_or_default();
                let more = match alert.more {
                    0 => String::new(),
                    more => format!(" ({more} earlier alert(s) not yet seen)"),
                };
                format!(
                    "\r\nCanary `{name}`{job} in session {session} chirped at {at}: {alert} ({value}){more}.\r\n{todo} \
                     `resolute canary seen {id} --through {at}` marks it seen from here.\r\n",
                    id = alert.canary_id,
                    name = clean(&alert.name),
                    session = alert.session_id,
                    at = alert.at,
                    alert = clean(&alert.alert),
                    value = clean(&alert.alert_value),
                    todo = super::canaries::WHAT_TO_DO,
                )
            }
        }
    }
}

pub fn who_is_asked(
    holder: Option<&Value>,
    home_device: Option<&str>,
    the_machine_is_there: bool,
    open: &[String],
    recent_first: &[String],
) -> Asked {
    let wanted = match holder {
        Some(held) if held["kind"] == "device" => held["id"].as_str().map(str::to_string),
        Some(_) => None,
        None => home_device.map(str::to_string),
    };
    let device = match &wanted {
        Some(device) if open.contains(device) => Some(device.clone()),
        None if the_machine_is_there => None,
        _ => recent_first.iter().find(|id| open.contains(id)).cloned(),
    };
    Asked { wanted, device }
}

pub fn where_it_moves(asked: &Asked, open: &[String], recent_first: &[String]) -> Option<String> {
    if asked.moved_when_raised() {
        return None;
    }
    recent_first
        .iter()
        .find(|id| open.contains(id) && Some(id.as_str()) != asked.device.as_deref() && Some(id.as_str()) != asked.wanted.as_deref())
        .cloned()
}

impl Inner {
    fn devices_with_a_page_open(&self, home: &std::path::Path) -> Vec<String> {
        let mut open: Vec<String> = self
            .page_lists
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter_map(std::sync::Weak::upgrade)
            .filter(|page| page.can_be_asked(home))
            .filter_map(|page| page.device())
            .collect();
        open.sort();
        open.dedup();
        open
    }

    fn a_devices_pages_hear(&self, device: &str, message: &ServerMessage, already_heard: &[usize]) -> bool {
        let pages: Vec<_> = self
            .page_lists
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter_map(std::sync::Weak::upgrade)
            .filter(|page| page.device().as_deref() == Some(device))
            .collect();
        let frame = super::protocol::encode(&message.to_json());
        for page in pages.iter().filter(|page| !already_heard.contains(&(Arc::as_ptr(page) as usize))) {
            page.push(frame.clone());
        }
        !pages.is_empty()
    }

    fn pages_watching(&self, session_id: &str) -> Vec<usize> {
        let session = self.sessions.lock().unwrap_or_else(|e| e.into_inner()).get(session_id).cloned();
        let parent = session.as_ref().and_then(|session| session.headless_parent.clone()).and_then(|parent| self.sessions.lock().unwrap_or_else(|e| e.into_inner()).get(&parent).cloned());
        session.iter().chain(parent.iter()).flat_map(|session| session.clients.lock().unwrap_or_else(|e| e.into_inner()).iter().filter_map(|client| client.page_heard()).collect::<Vec<_>>()).collect()
    }

    fn still_asking(&self, session_id: &str, call_id: &str) -> bool {
        self.broker.outstanding(session_id).iter().any(|pending| pending.call_id == call_id)
    }
}

impl TellTheClients {
    fn move_once_if_unanswered(&self, session_id: &str, call_id: &str, asked: Asked, message: &ServerMessage, answer_by: Option<Instant>) {
        if asked.moved_when_raised() || answer_by.is_some_and(|by| by <= Instant::now() + self.moves_after) {
            return;
        }
        let inner = self.sessions.clone();
        let home = self.home.clone();
        let after = self.moves_after;
        let (session_id, call_id, message) = (session_id.to_string(), call_id.to_string(), message.clone());
        let _ = std::thread::Builder::new().name("question-moves".into()).spawn(move || {
            std::thread::sleep(after);
            let Some(inner) = inner.upgrade() else {
                return;
            };
            let open = inner.devices_with_a_page_open(&home);
            let recent = super::devices::most_recently_active_first(&home);
            let Some(next) = where_it_moves(&asked, &open, &recent) else {
                return;
            };
            let mut asked_of = inner.asked_of.lock().unwrap_or_else(|e| e.into_inner());
            if !inner.still_asking(&session_id, &call_id) {
                return;
            }
            asked_of.insert((session_id.clone(), call_id.clone()), Asked { wanted: asked.wanted.clone(), device: Some(next.clone()) });
            inner.a_devices_pages_hear(&next, &message, &inner.pages_watching(&session_id));
        });
    }
}

impl super::perm::Announce for TellTheClients {
    fn raised(&self, session_id: &str, message: &ServerMessage, answer_by: Option<Instant>) {
        let Some(inner) = self.sessions.upgrade() else {
            return;
        };
        let session = inner
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(session_id)
            .map(Arc::clone);
        let Some(session) = session else {
            return;
        };
        let parent = session
            .headless_parent
            .as_ref()
            .and_then(|parent_id| inner.sessions.lock().unwrap_or_else(|e| e.into_inner()).get(parent_id).cloned());
        let settled_for = match message {
            ServerMessage::PermResolved { call_id, .. } => inner.asked_of.lock().unwrap_or_else(|e| e.into_inner()).remove(&(session_id.to_string(), call_id.clone())),
            _ => None,
        };
        let asked = match message {
            ServerMessage::PermRequest { call_id, .. } => {
                let holding = parent.as_ref().unwrap_or(&session);
                let holder = holding.held_by.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let the_machine_is_there = holding
                    .clients
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .any(|client| client.device().is_none() && client.asks_a_person());
                let asked = who_is_asked(
                    holder.as_ref(),
                    super::devices::the_home_device(&self.home).as_deref(),
                    the_machine_is_there,
                    &inner.devices_with_a_page_open(&self.home),
                    &super::devices::most_recently_active_first(&self.home),
                );
                let mut asked_of = inner.asked_of.lock().unwrap_or_else(|e| e.into_inner());
                asked_of.retain(|(session, call), _| inner.still_asking(session, call));
                asked_of.insert((session_id.to_string(), call_id.clone()), asked.clone());
                Some(asked)
            }
            _ => None,
        };
        let reaches = |client: &Client| match &asked {
            Some(asked) => client.device().is_none_or(|held| Some(&held) == asked.device.as_ref()) || client.a_page_that_can_be_asked(&self.home),
            None => true,
        };
        let mut heard_by_pages = Vec::new();
        let mut heard_by_devices = Vec::new();
        let mut a_person_heard = false;
        if let Some(parent) = &parent {
            for client in parent.clients.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|client| reaches(client)) {
                heard_by_pages.extend(client.page_heard());
                heard_by_devices.extend(client.device());
                a_person_heard |= client.asks_a_person();
                if client.view == View::Events { client.send(message); }
                else if let ServerMessage::PermRequest { call_id, facts, .. } = message {
                    client.send(&ServerMessage::Output {
                        session_id: parent.id.clone(),
                        bytes: format!("\r\nChild {session_id} needs permission:\r\n{}\r\nAnswer with `resolute session approve {session_id} <yes|no|session|always|folder> --call {call_id}`.\r\n", facts.join("\r\n")).into_bytes(),
                    });
                    client.send(message);
                } else if matches!(message, ServerMessage::PermResolved { .. }) {
                    client.send(message);
                }
            }
        }
        for client in session.clients.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|client| reaches(client)) {
            heard_by_pages.extend(client.page_heard());
            heard_by_devices.extend(client.device());
            a_person_heard |= client.asks_a_person();
            client.send(message);
        }
        for device in settled_for.iter().flat_map(|asked| [asked.wanted.clone(), asked.device.clone()]).flatten() {
            inner.a_devices_pages_hear(&device, message, &heard_by_pages);
        }
        let (Some(asked), ServerMessage::PermRequest { call_id, .. }) = (asked, message) else {
            return;
        };
        if let Some(device) = asked.device.as_deref().filter(|device| !heard_by_devices.iter().any(|heard| heard == device)) {
            a_person_heard |= inner.a_devices_pages_hear(device, message, &heard_by_pages);
        }
        if !a_person_heard {
            inner.asked_of.lock().unwrap_or_else(|e| e.into_inner()).remove(&(session_id.to_string(), call_id.clone()));
        }
        self.move_once_if_unanswered(session_id, call_id, asked, message, answer_by);
    }
}

thread_local! {
    static WORKER_REGISTRY: std::cell::RefCell<Option<Registry>> = const { std::cell::RefCell::new(None) };
}

pub(crate) struct WorkerRegistry {
    held: Option<Registry>,
    _stopping: crate::sandbox::kill::StopScope,
}

impl WorkerRegistry {
    pub(crate) fn enter(registry: Registry) -> Self {
        let stopping = crate::sandbox::kill::stop_with_scoped(Some(Arc::clone(&registry.inner.stopping)));
        Self { held: WORKER_REGISTRY.with(|held| held.replace(Some(registry))), _stopping: stopping }
    }
}

pub(crate) fn registry_of_this_worker() -> Option<Registry> {
    WORKER_REGISTRY.with(|held| held.borrow().clone())
}

pub(crate) struct CarriedRegistry {
    held: Option<Registry>,
}

impl CarriedRegistry {
    pub(crate) fn into_this_thread(registry: Option<Registry>) -> Self {
        Self { held: WORKER_REGISTRY.with(|held| held.replace(registry)) }
    }
}

impl Drop for CarriedRegistry {
    fn drop(&mut self) {
        WORKER_REGISTRY.with(|held| {
            held.replace(self.held.take());
        });
    }
}

fn the_folder_identity(path: &std::path::Path) -> Option<(u64, u64, Option<u128>)> {
    use std::os::unix::fs::MetadataExt;
    let held = std::fs::metadata(path).ok()?;
    let born = crate::storage::birth::of_path(path, true).map(|born| born.as_nanos());
    Some((held.dev(), held.ino(), born))
}

fn the_same_folder(held: (u64, u64, Option<u128>), now: (u64, u64, Option<u128>)) -> bool {
    (held.0, held.1) == (now.0, now.1)
        && match (held.2, now.2) {
            (Some(held_born), Some(now_born)) => held_born == now_born,
            _ => true,
        }
}

pub(crate) fn project_live_in_this_worker(root: &std::path::Path) -> Option<Vec<crate::projects::board::Live>> {
    WORKER_REGISTRY.with(|held| held.borrow().as_ref().map(|registry| registry.project_live(root)))
}

impl Drop for WorkerRegistry {
    fn drop(&mut self) {
        WORKER_REGISTRY.with(|held| { held.replace(self.held.take()); });
    }
}

pub(crate) struct AgentRegistration { registry: Registry, session: Arc<Session>, _worker: WorkerRegistry, _processes: crate::sandbox::kill::SessionProcesses }
impl AgentRegistration {
    pub(crate) fn adopt(registry: Registry, prepared: &mut crate::cli::agent::Prepared) -> Result<Self, String> {
        let child = &prepared.session;
        let entering = crate::projects::lifecycle::admit_into(&registry.home, std::path::Path::new(child.project_path()), crate::projects::lifecycle::Entry::Session)?;
        let _admission = registry.inner.admission.lock().unwrap_or_else(|e| e.into_inner());
        if !registry.lifecycle.accepting() || registry.inner.stopping.load(Ordering::SeqCst) { return Err("The daemon is shutting down; the operator can retry the wake after restarting it.".into()); }
        let session = Arc::new(Session {
            id: child.id().to_string(), project_path: child.project_path().to_string(), project_identity: the_folder_identity(std::path::Path::new(child.project_path())), model: Mutex::new(child.serving_model_id().unwrap_or_default().to_string()), fell_back_to: Mutex::new(None),
            headless_parent: None, started: Instant::now(), began_epoch: child.began_epoch(),
            state: Mutex::new(crate::session::state::State::Running), worked_to: Mutex::new(None), state_since: Mutex::new(Instant::now()), clients: Mutex::new(Vec::new()),
            input: Mutex::new(Input::default()), terminal_preamble: Mutex::new(Vec::new()), ready: Condvar::new(), size: Mutex::new((80, 24)),
            turns: AtomicU64::new(child.turns()), last_turn: LastTurn::default(), model_error: None, offered: Mutex::new(None), mcp_offered: Mutex::new(None), finished: AtomicBool::new(false),
            unanswered: Mutex::new(None), kill_reason: Mutex::new(None),
            killed: Arc::new(AtomicBool::new(false)), ending: Arc::new(AtomicBool::new(false)), turn_cancel: Arc::new(AtomicBool::new(false)), stopping: Mutex::new(()), shutdown_detached: AtomicBool::new(false), starting_client: AtomicU64::new(NO_FIRST_CLIENT), stopped_by: AtomicU64::new(NO_FIRST_CLIENT), held_by: Mutex::new(None), teardown: Mutex::new(()),
            first_client_id: AtomicU64::new(NO_FIRST_CLIENT), modes: Mutex::new(Vec::new()), models_it_can_serve: prepared.menu.models.clone(),
            external: Mutex::new(VecDeque::new()), revocations: Mutex::new(VecDeque::new()),
            external_waiting: Mutex::new(HashMap::new()), relay_limits: Mutex::new(HashMap::new()), scrollback: Mutex::new(Scrollback::default()), plain_scrollback: Mutex::new(Scrollback::default()), readouts: Mutex::new(None), asking: AtomicBool::new(false), input_waiting: AtomicBool::new(false), answer_awaited: AtomicBool::new(false), question: AtomicU64::new(0), answer_is_secret: AtomicBool::new(false), answer_needs: AtomicU8::new(super::levels::Level::Write as u8), a_canary_reported: AtomicBool::new(false), at_the_prompt: AtomicBool::new(false), chats_waiting: Mutex::new(VecDeque::new()), chats_taken: Mutex::new(HashMap::new()), prompt_entries: AtomicU64::new(0),
        });
        registry.inner.sessions.lock().unwrap_or_else(|e| e.into_inner()).insert(child.id().to_string(), Arc::clone(&session));
        registry.inner.agent_workers.lock().unwrap_or_else(|e| e.into_inner()).insert(child.id().to_string());
        drop(_admission);
        drop(entering);
        registry.broker.a_run_begins(child.id());
        prepared.own_by_daemon(registry.broker.clone());
        prepared.cancel_calls_on(Arc::clone(&session.killed));
        prepared.end_turns_on(Arc::clone(&session.ending));
        prepared.publish_tools_to(Arc::new(OfferedTools(Arc::clone(&session))));
        let watching = Arc::clone(&session);
        prepared.observe_events(Box::new(move |event| {
            watching.follow_the_model(event);
            if event.event_type == "session_state_change"
                && let Some(state) = event.payload.get("to_state").and_then(Value::as_str).and_then(crate::session::state::State::parse) { watching.mirror_state(state); }
            if event.event_type == "model_turn"
                && let Some(turn) = event.payload.get("turn").and_then(Value::as_u64) { watching.turns.store(turn, Ordering::SeqCst); }
            watching.broadcast_event(serde_json::from_str(&event.to_json()).unwrap_or(Value::Null));
        }));
        registry.sessions_changed();
        let worker = WorkerRegistry::enter(registry.clone());
        let processes = crate::sandbox::kill::session_processes_scoped(&session.id);
        Ok(Self { registry, session, _worker: worker, _processes: processes })
    }
}
impl Drop for AgentRegistration {
    fn drop(&mut self) {
        let state = crate::session::Meta::read(&crate::storage::Layout::at(&self.registry.home), &self.session.id).map(|meta| meta.state).unwrap_or(crate::session::state::State::Detached);
        self.session.set_state(state);
        self._processes.release_owned_processes();
        self.session.settle();
        self.session.broadcast_all(&ServerMessage::Closed { session_id: self.session.id.clone(), state: state.as_str().into(), reason: "agent wake finished".into() });
        self.registry.inner.sessions.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.session.id);
        self.registry.inner.agent_workers.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.session.id);
        self.registry.broker.forget_where_it_asks(&self.session.id);
        self.registry.sessions_changed();
    }
}

pub(crate) struct ChildRegistration {
    registry: Registry,
    session: Arc<Session>,
}

struct Reservation {
    registry: Registry,
    slot: bool,
    resume: Option<String>,
}

impl Reservation {
    fn take(registry: &Registry, slot: bool, resume: Option<&str>) -> Result<Reservation, String> {
        let mut held = registry.inner.being_prepared.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(id) = resume
            && !held.1.insert(id.to_string()) {
                return Err(format!(
                    "Session {id} is already being resumed in this daemon, so it was not resumed twice."
                ));
            }
        if slot {
            held.0 += 1;
        }
        Ok(Reservation { registry: registry.clone(), slot, resume: resume.map(str::to_string) })
    }
}

const ARRIVING: &str = "arriving-";

const A_PREPARING_ARRIVAL_HOLDS_ITS_PLACE_FOR: Duration = Duration::from_secs(30);

fn holds_its_place(held: &str, inner: &Inner) -> bool {
    let started = inner.preparing_since.lock().unwrap_or_else(|e| e.into_inner()).get(held).copied();
    holds_its_place_at(held, started, Instant::now())
}

fn holds_its_place_at(held: &str, started: Option<Instant>, at: Instant) -> bool {
    !held.starts_with(ARRIVING) || started.is_some_and(|since| at.saturating_duration_since(since) < A_PREPARING_ARRIVAL_HOLDS_ITS_PLACE_FOR)
}

struct QueuePlace {
    registry: Registry,
    held: Option<String>,
}

impl QueuePlace {
    fn hold(registry: &Registry, waits: bool) -> QueuePlace {
        let held = waits.then(|| format!("{ARRIVING}{}", crate::session::live::new_id()));
        if let Some(token) = &held {
            let mut waiting = registry.inner.waiting_for_a_slot.lock().unwrap_or_else(|e| e.into_inner());
            registry.inner.preparing_since.lock().unwrap_or_else(|e| e.into_inner()).insert(token.clone(), Instant::now());
            waiting.push_back(token.clone());
        }
        QueuePlace { registry: registry.clone(), held }
    }

    fn becomes(mut self, id: &str) {
        let Some(token) = self.held.take() else {
            return;
        };
        let mut waiting = self.registry.inner.waiting_for_a_slot.lock().unwrap_or_else(|e| e.into_inner());
        self.registry.inner.preparing_since.lock().unwrap_or_else(|e| e.into_inner()).remove(&token);
        match waiting.iter_mut().find(|held| **held == token) {
            Some(place) => *place = id.to_string(),
            None => waiting.push_back(id.to_string()),
        }
    }
}

impl Drop for QueuePlace {
    fn drop(&mut self) {
        if let Some(token) = self.held.take() {
            self.registry.inner.waiting_for_a_slot.lock().unwrap_or_else(|e| e.into_inner()).retain(|held| *held != token);
            self.registry.inner.preparing_since.lock().unwrap_or_else(|e| e.into_inner()).remove(&token);
        }
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut held = self.registry.inner.being_prepared.lock().unwrap_or_else(|e| e.into_inner());
        if self.slot {
            held.0 = held.0.saturating_sub(1);
        }
        if let Some(id) = &self.resume {
            held.1.remove(id);
        }
    }
}

impl ChildRegistration {
    pub(crate) fn current(parent: &str, child: &crate::session::live::LiveSession) -> Result<Option<Self>, String> {
        let Some(registry) = WORKER_REGISTRY.with(|held| held.borrow().clone()) else { return Ok(None); };
        let _admission = registry.inner.admission.lock().unwrap_or_else(|e| e.into_inner());
        if !registry.lifecycle.accepting() { return Err("The daemon is shutting down and cannot start a child. The manual explains this under \"When a session or worker cannot start\".".into()); }
        let agents_outside = registry.agent_sessions_outside_the_registry();
        let mut sessions = registry.inner.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let owner = sessions.get(parent).ok_or_else(|| "The parent session is no longer running.".to_string())?;
        if owner.killed.load(Ordering::SeqCst) || owner.finished.load(Ordering::SeqCst) {
            return Err("The parent session is ending and cannot start a child. The manual explains this under \"When a session or worker cannot start\".".into());
        }
        let reserved = registry.inner.being_prepared.lock().unwrap_or_else(|e| e.into_inner()).0;
        if CHILDREN_COUNT_TOWARD_SESSION_LIMIT && reserved + sessions.values().filter(|s| holds_a_slot(s)).count() + agents_outside >= registry.max_sessions {
            return Err("The daemon session limit leaves no room for a child. The manual explains this under \"When a session or worker cannot start\".".into());
        }
        if sessions.contains_key(child.id()) { return Err(format!("Session {} is already registered.", child.id())); }
        let session = Arc::new(Session {
            id: child.id().to_string(), project_path: owner.project_path.clone(), project_identity: owner.project_identity, model: Mutex::new(owner.chosen_model()), fell_back_to: Mutex::new(None),
            headless_parent: Some(parent.to_string()), started: Instant::now(), began_epoch: child.began_epoch(),
            state: Mutex::new(crate::session::state::State::Running), worked_to: Mutex::new(None), state_since: Mutex::new(Instant::now()), clients: Mutex::new(Vec::new()),
            input: Mutex::new(Input::default()), terminal_preamble: Mutex::new(Vec::new()), ready: Condvar::new(), size: Mutex::new((80, 24)),
            turns: AtomicU64::new(child.turns()), last_turn: LastTurn::default(), model_error: None, offered: Mutex::new(None), mcp_offered: Mutex::new(None), finished: AtomicBool::new(false),
            unanswered: Mutex::new(None), kill_reason: Mutex::new(None),
            killed: Arc::new(AtomicBool::new(false)), ending: Arc::new(AtomicBool::new(false)), turn_cancel: Arc::new(AtomicBool::new(false)), stopping: Mutex::new(()), shutdown_detached: AtomicBool::new(false), starting_client: AtomicU64::new(NO_FIRST_CLIENT), stopped_by: AtomicU64::new(NO_FIRST_CLIENT), held_by: Mutex::new(None), teardown: Mutex::new(()),
            first_client_id: AtomicU64::new(NO_FIRST_CLIENT), modes: Mutex::new(Vec::new()), models_it_can_serve: Vec::new(),
            external: Mutex::new(VecDeque::new()), revocations: Mutex::new(VecDeque::new()),
            external_waiting: Mutex::new(HashMap::new()), relay_limits: Mutex::new(HashMap::new()), scrollback: Mutex::new(Scrollback::default()), plain_scrollback: Mutex::new(Scrollback::default()), readouts: Mutex::new(None), asking: AtomicBool::new(false), input_waiting: AtomicBool::new(false), answer_awaited: AtomicBool::new(false), question: AtomicU64::new(0), answer_is_secret: AtomicBool::new(false), answer_needs: AtomicU8::new(super::levels::Level::Write as u8), a_canary_reported: AtomicBool::new(false), at_the_prompt: AtomicBool::new(false), chats_waiting: Mutex::new(VecDeque::new()), chats_taken: Mutex::new(HashMap::new()), prompt_entries: AtomicU64::new(0),
        });
        let rebel_going_off = owner.revocations.lock().unwrap_or_else(|e| e.into_inner()).iter()
            .find(|held| matches!(held.what, crate::cli::ui::screen::Revoked::Rebel | crate::cli::ui::screen::Revoked::RebelOfTheParent))
            .map(|held| held.operator.clone());
        if let Some(operator) = rebel_going_off {
            session.queue_revocation(crate::cli::ui::screen::Revoked::RebelOfTheParent, &operator, None);
        }
        sessions.insert(child.id().to_string(), Arc::clone(&session));
        drop(sessions);
        drop(_admission);
        registry.sessions_changed();
        Ok(Some(Self { registry, session }))
    }

    pub(crate) fn counted_as_agent_worker(&self) {
        self.registry.inner.agent_workers.lock().unwrap_or_else(|e| e.into_inner()).insert(self.session.id.clone());
    }

    pub(crate) fn session(&self) -> Arc<Session> { Arc::clone(&self.session) }

    pub(crate) fn enter(&self) -> WorkerRegistry { WorkerRegistry::enter(self.registry.clone()) }

    pub(crate) fn observe(&self, child: &mut crate::session::live::LiveSession) {
        let session = Arc::clone(&self.session);
        child.observe(Box::new(move |event| {
            if session.follow_the_model(event) {
                session.broadcast_all(&ServerMessage::Changed { session_id: session.id.clone() });
            }
            if event.event_type == "session_state_change"
                && let Some(state) = event.payload.get("to_state").and_then(Value::as_str).and_then(crate::session::state::State::parse) { session.mirror_state(state); }
            if event.event_type == "model_turn"
                && let Some(turn) = event.payload.get("turn").and_then(Value::as_u64) { session.turns.store(turn, Ordering::SeqCst); }
            session.broadcast_event(serde_json::from_str(&event.to_json()).unwrap_or(Value::Null));
        }));
    }

    pub(crate) fn permission_route(&self) -> crate::session::turn::PermissionRoute {
        crate::session::turn::PermissionRoute::Daemon { broker: self.registry.broker.clone(), session_id: self.session.id.clone() }
    }
}

impl Drop for ChildRegistration {
    fn drop(&mut self) {
        crate::sandbox::kill::kill_tree(&self.session.id);
        let layout = crate::storage::Layout::at(&self.registry.home);
        if crate::session::Meta::read_logged(&layout, &self.session.id).is_some_and(|meta| !meta.state.is_terminal() && meta.state != crate::session::state::State::Detached) {
            let policy = self.registry.session_file_policy();
            match crate::session::live::LiveSession::resume(&layout, policy, 4096, &self.session.id) {
                Ok(mut child) => {
                    self.observe(&mut child);
                    if child.state() == crate::session::state::State::Created { let _ = child.transition(crate::session::state::State::Running, crate::session::state::Reason::Error); }
                    let state = if self.session.stopped() { crate::session::state::State::Killed } else { crate::session::state::State::Failed };
                    if let Some(reason) = self.session.the_kill_reason().filter(|_| self.session.stopped()) { child.killed_because(&reason); }
                    if let Err(why) = child.end_saying(state, crate::session::state::Reason::ending(state), "child worker ended before completing") { super::log::fault(&layout, &why.to_string()); }
                }
                Err(why) => super::log::fault(&layout, &why),
            }
        }
        self.registry.broker.cancel(&self.session.id, "the child ended");
        self.session.abandon_external();
        let state = self.session.state();
        let message = ServerMessage::Closed {
            session_id: self.session.id.clone(), state: state.as_str().to_string(), reason: "child ended".to_string(),
        };
        crate::sandbox::kill::release_session_processes(&self.session.id);
        self.session.broadcast_all(&message);
        self.registry.announce_to_parent_watchers(&self.session, &message);
        self.session.settle();
        self.registry.inner.sessions.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.session.id);
        self.registry.inner.agent_workers.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.session.id);
        self.registry.sessions_changed();
    }
}

impl Session {
    pub(crate) fn stopped(&self) -> bool { self.killed.load(Ordering::SeqCst) }

    pub(crate) fn the_kill_reason(&self) -> Option<String> {
        self.kill_reason.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub(crate) fn detached_by_shutdown(&self) -> bool { self.stopped() && self.shutdown_detached.load(Ordering::SeqCst) }
    pub(crate) fn cancellation(&self) -> Arc<AtomicBool> { Arc::clone(&self.killed) }
    fn withdraw_rebel(&self, operator: &str, completed: Option<std::sync::mpsc::Sender<Result<(), String>>>) {
        self.queue_revocation(crate::cli::ui::screen::Revoked::Rebel, operator, completed);
    }
    fn queue_revocation(&self, what: crate::cli::ui::screen::Revoked, operator: &str, completed: Option<std::sync::mpsc::Sender<Result<(), String>>>) {
        let _input = self.input.lock().unwrap_or_else(|e| e.into_inner());
        self.revocations.lock().unwrap_or_else(|e| e.into_inner()).push_back(crate::cli::ui::screen::Revocation {
            what, operator: operator.to_string(), completed,
        });
        self.ready.notify_all();
    }
    pub(crate) fn child_revocations(&self) -> Vec<crate::cli::ui::screen::Revocation> {
        self.revocations.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect()
    }
}

pub const REVOCATION_WAIT: Duration = Duration::from_secs(5);

fn turns_rebel_off(text: &str) -> bool {
    if !text.trim_start().starts_with('/') { return false; }
    let mut menu = crate::cli::ui::statusbar::Menu::new(Vec::new(), Vec::new(), Vec::new());
    matches!(crate::cli::slash::run(text, &mut menu, &[], &[]), crate::cli::slash::Effect::Rebel(crate::cli::slash::RebelCommand::Off))
}

pub const CLIENT_LEFT: &str = "client disconnected";

const INTERRUPT: &[u8] = &[0x03];

pub enum Unanswered {
    NotAsking,
    NotThisQuestion,
    NotForASecret,
    Refused(String),
}

fn typed_line(text: &str) -> Vec<u8> {
    let body = text.strip_suffix('\n').map(|rest| rest.strip_suffix('\r').unwrap_or(rest)).unwrap_or(text);
    let mut bytes = Vec::new();
    match body.contains(['\n', '\r']) {
        true => {
            bytes.extend_from_slice(PASTE_STARTS);
            bytes.extend_from_slice(body.replace(PASTE_END_TEXT, "").as_bytes());
            bytes.extend_from_slice(PASTE_ENDS);
        }
        false => bytes.extend_from_slice(body.as_bytes()),
    }
    bytes.push(b'\r');
    bytes
}

const HANDED_OVER: &str = "this terminal handed interactive control to another that was watching";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhatTheKillDid {
    StoppedIt,
    AbandonedIt { was: crate::session::state::State },
}

pub const BOARDS_WATCHED: usize = 32;

pub const QUESTION_OPEN: &str = "The session is asking a question. Open it to answer.";

#[derive(Clone)]
pub struct Registry {
    inner: Arc<Inner>,
    broker: Broker,
    home: std::path::PathBuf,
    max_sessions: usize,
    slots_held_by_memory: bool,
    lifecycle: super::state::Lifecycle,
}

impl Registry {
    pub fn slots_held_down_by_memory(mut self, held: bool) -> Registry {
        self.slots_held_by_memory = held;
        self
    }

    pub fn route_elicitation_to(&self, route: Option<Arc<dyn crate::mcp::elicitation::Route>>) {
        *self
            .inner
            .elicit_to
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = route;
    }

    pub(crate) fn admit(&self) -> Admission {
        self.admit_request(None).expect("an admission without a durable request cannot fail")
    }

    fn admit_request(&self, request: Option<HeldRequest>) -> Result<Admission, String> {
        self.admit_request_with_clock(request, std::time::SystemTime::now)
    }

    fn admit_request_with_clock(&self, request: Option<HeldRequest>, now: impl FnOnce() -> std::time::SystemTime) -> Result<Admission, String> {
        let mut state = self.inner.admission.lock().unwrap_or_else(|why| why.into_inner());
        let held = if state.restarting {
            request.map(|request| self.store_restart_request(&request)).transpose()?
        } else { None };
        while state.restarting {
            state = self.inner.admission_changed.wait(state).unwrap_or_else(|why| why.into_inner());
        }
        if let Some(path) = held {
            let archived = self.home.join("restart-held/expired").join(path.file_name().expect("stored request has a file name"));
            let Some(path) = self.fresh_restart_requests(vec![path], now()).pop() else {
                return Err(format!("The held request expired before admission. The operator must check {} and the daemon log before resending it.", archived.display()));
            };
            if let Err(why) = std::fs::remove_file(&path) {
                if why.kind() == std::io::ErrorKind::NotFound {
                    let said = "The old daemon did not run the held request because the saved copy is no longer present. The operator must check the daemon log and session before resending it.".to_string();
                    super::log::note(&crate::storage::Layout::at(&self.home), &said);
                    return Err(said);
                }
                let said = format!("The held input is admitted now, but its saved copy could not be removed ({why}). The operator must remove {} before the next daemon start to prevent a replay.", path.display());
                super::log::note(&crate::storage::Layout::at(&self.home), &said);
                self.inner.restart_notices.lock().unwrap_or_else(|why| why.into_inner()).push(said);
            }
        }
        state.entering += 1;
        Ok(Admission { inner: self.inner.clone() })
    }

    fn prepare_restart_requests_directory(folder: &std::path::Path) -> Result<(), String> {
        use std::os::unix::fs::DirBuilderExt;
        match std::fs::DirBuilder::new().mode(0o700).create(folder) {
            Ok(()) => {},
            Err(why) if why.kind() == std::io::ErrorKind::AlreadyExists => {
                let metadata = std::fs::symlink_metadata(folder).map_err(|why| why.to_string())?;
                if metadata.file_type().is_symlink() {
                    return Err(format!("{} is a symbolic link. The operator must restore the restart-held directory before retrying the request.", folder.display()));
                }
                super::workspace::resolved(&folder.to_string_lossy()).map_err(|why| why.message().to_string())?;
            },
            Err(why) => return Err(why.to_string()),
        }
        crate::storage::perms::tighten_directory(folder).map_err(|why| why.to_string())
    }

    fn store_restart_request(&self, request: &HeldRequest) -> Result<std::path::PathBuf, String> {
        let folder = self.home.join("restart-held");
        Self::prepare_restart_requests_directory(&folder).map_err(|why| format!("The restart cannot hold this request ({why}). The operator must repair {} and resend it.", folder.display()))?;
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let path = folder.join(format!("{at:039}-{}.json", new_input_id()));
        let bytes = serde_json::to_vec(&request.to_json()).map_err(|why| why.to_string())?;
        crate::storage::atomic::write_new(&path, &bytes, crate::storage::perms::Policy::default(), crate::storage::perms::Class::Private)
            .map_err(|why| format!("The restart cannot hold this request ({why}). The operator must repair {} and resend it.", path.display()))?;
        Ok(path)
    }

    pub(crate) fn admit_agent_cron(&self, agent: &str, cwd: &std::path::Path, expression: &str, at: &str) -> Result<Admission, String> {
        self.admit_request(Some(HeldRequest::AgentCron { agent: agent.to_string(), cwd: cwd.to_path_buf(), expression: expression.to_string(), at: at.to_string() }))
    }

    pub(crate) fn admit_automation(&self, store: &crate::storage::automations::Automations, project: &str, id: i64, epoch: i64, on_request: bool) -> Result<Admission, String> {
        self.admit_request(Some(HeldRequest::Automation { store: store.root().to_path_buf(), results: store.results_dir(), project: project.to_string(), id, epoch, on_request }))
    }

    pub(crate) fn admit_session_start(&self, project: &str, resume: Option<&str>, model: &str, asked: &crate::daemon::protocol::Asked, task: Option<&str>, principal: &Arc<dyn Sink>) -> Result<Admission, String> {
        self.admit_request(Some(HeldRequest::Start { project: project.to_string(), resume: resume.map(str::to_string), model: Some(model.to_string()), asked: asked.clone(), first_task: None, task: task.map(str::to_string), principal: Some(HeldPrincipal::capture(principal.as_ref(), &self.home)) }))
    }

    pub(crate) fn hold_for_restart<T>(&self, scan: impl FnOnce() -> T, clear: impl FnOnce(&T) -> bool) -> Result<T, String> {
        let mut state = self.inner.admission.lock().unwrap_or_else(|why| why.into_inner());
        if state.entering != 0 {
            return Err("A turn is being admitted. The restart will wait for it to finish.".into());
        }
        if self.inner.sessions.lock().unwrap_or_else(|why| why.into_inner()).values().any(|session| {
            !session.input.lock().unwrap_or_else(|why| why.into_inner()).queue.is_empty() || session.has_external() || session.a_canary_may_wake() || !session.chats_waiting.lock().unwrap_or_else(|why| why.into_inner()).is_empty()
        }) {
            return Err("A session has queued input. The restart will wait for its turn to finish.".into());
        }
        let result = scan();
        if clear(&result) { state.restarting = true; }
        Ok(result)
    }

    pub(crate) fn release_restart_hold(&self) {
        let mut state = self.inner.admission.lock().unwrap_or_else(|why| why.into_inner());
        state.restarting = false;
        self.inner.admission_changed.notify_all();
    }

    fn fresh_restart_requests(&self, paths: Vec<std::path::PathBuf>, now: std::time::SystemTime) -> Vec<std::path::PathBuf> {
        let now = now.duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let folder = self.home.join("restart-held/expired");
        let mut fresh = Vec::new();
        let mut expired = 0;
        let mut oldest = now;
        for path in paths {
            let at = path.file_name().and_then(|name| name.to_str()).and_then(|name| name.split_once('-'))
                .and_then(|(stamp, _)| stamp.parse::<u128>().ok());
            if at.is_some_and(|at| now.checked_sub(at).is_some_and(|age| age < Duration::from_secs(600).as_nanos())) {
                fresh.push(path);
                continue;
            }
            let result = (|| -> Result<(), String> {
                Self::prepare_restart_requests_directory(&folder)?;
                let target = folder.join(path.file_name().ok_or("a held request has no file name")?);
                match std::fs::symlink_metadata(&target) {
                    Ok(_) => return Err("an expired request with that name already exists".into()),
                    Err(why) if why.kind() == std::io::ErrorKind::NotFound => {},
                    Err(why) => return Err(why.to_string()),
                }
                std::fs::rename(&path, target).map_err(|why| why.to_string())
            })();
            if let Err(why) = result {
                let said = format!("A request held during the restart was not run because it is expired or has no valid time, but could not be moved aside ({why}). The operator must inspect {} before retrying it.", path.display());
                super::log::note(&crate::storage::Layout::at(&self.home), &said);
                self.inner.restart_notices.lock().unwrap_or_else(|why| why.into_inner()).push(said);
            } else {
                expired += 1;
                oldest = oldest.min(at.filter(|at| *at <= now).unwrap_or(0));
            }
        }
        if expired != 0 {
            let said = format!("{expired} request{} made during the restart at Unix second {} were not run because they could not be admitted within 600 seconds (oldest age {} seconds; an invalid or future time is also expired). They are in {}, which keeps a request for {} days. The operator must review them before resending anything.", if expired == 1 { "" } else { "s" }, oldest / 1_000_000_000, now.saturating_sub(oldest) / 1_000_000_000, folder.display(), EXPIRED_HELD_KEPT.as_secs() / 86_400);
            super::log::note(&crate::storage::Layout::at(&self.home), &said);
            self.pages_hear(&ServerMessage::Notice { message: said.clone() });
            self.inner.restart_notices.lock().unwrap_or_else(|why| why.into_inner()).push(said);
        }
        fresh
    }

    fn forget_old_expired_requests(&self, now: std::time::SystemTime) {
        use std::os::unix::fs::MetadataExt;
        let folder = self.home.join("restart-held/expired");
        if std::fs::symlink_metadata(&folder).map_or(true, |metadata| metadata.file_type().is_symlink()) { return; }
        let Ok(entries) = std::fs::read_dir(&folder) else { return; };
        let now = now.duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
        for path in entries.filter_map(Result::ok).map(|entry| entry.path()) {
            let Ok(metadata) = std::fs::symlink_metadata(&path) else { continue; };
            if !metadata.is_file() { continue; }
            let set_aside = u64::try_from(metadata.ctime()).unwrap_or(0);
            if now.saturating_sub(set_aside) >= EXPIRED_HELD_KEPT.as_secs()
                && let Err(why) = std::fs::remove_file(&path)
            {
                super::log::note(&crate::storage::Layout::at(&self.home), &format!("An expired request held during a restart is past its {} days and could not be removed ({why}). The operator must remove {}.", EXPIRED_HELD_KEPT.as_secs() / 86_400, path.display()));
            }
        }
    }

    pub(crate) fn replay_restart_requests(&self) {
        self.forget_old_expired_requests(std::time::SystemTime::now());
        let Ok(entries) = std::fs::read_dir(self.home.join("restart-held")) else { return; };
        let layout = crate::storage::Layout::at(&self.home);
        let mut paths: Vec<_> = entries.filter_map(Result::ok).map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|ext| ext == "json")).collect();
        paths.sort();
        let mut paths = self.fresh_restart_requests(paths, std::time::SystemTime::now());
        paths.retain(|path| {
            let result = (|| -> Result<(), String> {
                let bytes = crate::storage::atomic::read_record_file(path).map_err(|why| why.to_string())?;
                if let HeldRequest::AgentCron { agent, at, .. } = HeldRequest::from_json(serde_json::from_slice(&bytes).map_err(|why| why.to_string())?)? {
                    crate::agents::index::record_cron_fire(&layout, &agent, &at, crate::storage::perms::Policy::configured_for_operator()).map_err(|why| why.to_string())?;
                }
                Ok(())
            })();
            if let Err(why) = &result { eprintln!("Held restart request {} remains on disk ({why}). The operator must repair it and restart the daemon.", path.display()); }
            result.is_ok()
        });
        for path in paths {
                let _entry = self.admit();
                if self.fresh_restart_requests(vec![path.clone()], std::time::SystemTime::now()).is_empty() { continue; }
                let result = (|| {
                    let bytes = crate::storage::atomic::read_record_file(&path).map_err(|why| why.to_string())?;
                    let request = HeldRequest::from_json(serde_json::from_slice(&bytes).map_err(|why| why.to_string())?)?;
                    self.replay_restart_request(request)
                })();
                let said = match result {
                    Ok(_) => match std::fs::remove_file(&path) {
                        Ok(()) => continue,
                        Err(why) => format!("The handled restart request {} remains on disk because its saved copy could not be removed ({why}). The operator must remove it before restarting the daemon to prevent a duplicate replay.", path.display()),
                    },
                    Err(why) => format!("Held restart request {} remains on disk after replay was refused ({why}). The operator must review the saved request and its session before restarting the daemon.", path.display()),
                };
                eprintln!("{said}");
                super::log::note(&layout, &said);
        }
    }

    fn replay_restart_request(&self, request: HeldRequest) -> Result<RestartReplay, String> {
        let _entry = self.admit();
        match request {
            HeldRequest::AgentCron { agent, cwd, expression, .. } => {
                let layout = crate::storage::Layout::at(&self.home);
                let agent = crate::agents::identity::installed(&layout).into_iter().find(|installed| installed.name == agent).ok_or("The held agent is not installed. The operator must restore its package before restarting the daemon.")?;
                let turn = crate::agents::wake::admit_cron(&layout, &cwd, &agent, &expression).map_err(|outcome| format!("The held agent did not wake ({}). The operator must repair its admission settings before restarting the daemon.", super::cron::skipped_reason(&outcome)))?;
                let entry = self.admit();
                std::thread::Builder::new().name("restart-held-cron".into()).spawn(move || {
                    let _entry = entry;
                    turn();
                }).map(|_| RestartReplay::Dispatched).map_err(|why| format!("The held agent's worker could not start ({why}). The operator must restart the daemon to retry it."))
            }
            HeldRequest::Automation { store, results, project, id, epoch, on_request } => {
                let store = crate::storage::automations::Automations::at(store, crate::storage::perms::Policy::configured_for_operator()).map_err(|why| why.to_string())?.keeping_results_in(results);
                let automation = store.get(id).map_err(|why| why.to_string())?;
                super::automate::fire(&store, self, &project, &automation, epoch, on_request, None).map(|_| RestartReplay::Dispatched)
            }
            HeldRequest::Start { project, resume, model, asked, first_task, task, principal } => {
                let principal = principal.map(|principal| Arc::new(principal) as Arc<dyn Sink>);
                if let Some(why) = principal.as_ref().and_then(|sink| sink.admission_refusal(&self.home)) { return Err(why); }
                if principal.as_ref().and_then(|sink| sink.remote_level(&self.home)).is_some_and(|level| level < super::levels::Level::Write) { return Err("The held start no longer has write access. The operator must restore access before restarting the daemon.".into()); }
                let asked_for = super::protocol::ClientMessage::SessionStart { project_path: project.clone(), model: model.clone().unwrap_or_default(), detach: true, task: task.clone(), asked: asked.clone(), resume: resume.clone() };
                let needed = super::levels::level_in_context(&asked_for, &self.home, self.broker());
                if principal.as_ref().and_then(|sink| sink.remote_level(&self.home)).is_some_and(|level| level < needed) { return Err("The held start asks for a mode or file reading that now needs more access than its sender holds. The operator must restore that access, or the sender starts the session again with the access it has.".into()); }
                let task = task.filter(|task| !task.trim().is_empty());
                let id = match resume.as_deref() {
                    Some(session) => match self.resume_asked_with(session, model.as_deref(), None, &asked, first_task.clone())? {
                        ResumePickup::Resumed(id) => id,
                        ResumePickup::AlreadyRunning(_) => {
                            let first_task = first_task.filter(|task| !task.text.trim().is_empty());
                            if task.is_none() && first_task.is_none() {
                                return Ok(RestartReplay::NothingToDispatch);
                            }
                            if let Some(first_task) = first_task {
                                if first_task.from_the_operator {
                                    self.input_composed_from(session, &first_task.text, principal.clone())?;
                                } else if matches!(first_task.text.as_str(), super::canaries::A_CANARY_REPORTED | super::reminders::A_REMINDER_IS_DUE) {
                                    self.require_input_open(session)?;
                                    self.get(session).ok_or_else(|| self.absent_live_session(session))?.hear_a_canary();
                                } else {
                                    self.input_the_daemon_composed_by(session, &first_task.text, "daemon")?;
                                }
                            }
                            if let Some(task) = task {
                                self.input_composed_from(session, &task, principal)?;
                            }
                            super::log::note(&crate::storage::Layout::at(&self.home), &format!("Held restart work was queued for the session resumed by an earlier held request ({session})."));
                            return Ok(RestartReplay::Dispatched);
                        }
                    },
                    None if first_task.is_none() => self.start_asked(&project, model.as_deref().unwrap_or_default(), None, &asked)?,
                    None => self.start_or_resume_asked(&project, None, None, None, first_task, model.as_deref(), &asked)?,
                };
                if let Some(task) = task { self.input_composed_from(&id, &task, principal)?; }
                Ok(RestartReplay::Dispatched)
            }
            HeldRequest::Keys { session, bytes, typed, principal } => {
                if principal.as_ref().and_then(|sink| sink.remote_level(&self.home)).is_some_and(|level| level < super::levels::Level::Write) { return Err("The held input no longer has write access. The operator must restore access before restarting the daemon.".into()); }
                if let Some(why) = principal.as_ref().and_then(|sink| sink.admission_refusal(&self.home)) { return Err(why); }
                self.resume_held_session(&session)?;
                let session = self.get(&session).ok_or_else(|| self.absent_live_session(&session))?;
                session.push_live_input_from(&bytes, principal.map(|principal| (self.home.clone(), Arc::new(principal) as Arc<dyn Sink>)), typed).map(|()| RestartReplay::Dispatched)
            }
            HeldRequest::Input { session, text, input_id, principal } => {
                if principal.as_ref().and_then(|sink| sink.remote_level(&self.home)).is_some_and(|level| level < super::levels::Level::Write) { return Err("The held input no longer has write access. The operator must restore access before restarting the daemon.".into()); }
                if let Some(why) = principal.as_ref().and_then(|sink| sink.admission_refusal(&self.home)) { return Err(why); }
                self.resume_held_session(&session)?;
                self.input_composed_identified(&session, &text, principal.map(|principal| Arc::new(principal) as Arc<dyn Sink>), input_id.as_deref()).map(|()| RestartReplay::Dispatched)
            }
        }
    }

    fn resume_held_session(&self, session: &str) -> Result<(), String> {
        if self.get(session).is_none_or(|live| live.state() == crate::session::state::State::Detached) {
            self.resume_asked(session, None, None, &crate::daemon::protocol::Asked::default())?;
        }
        Ok(())
    }

    pub fn new(home: impl Into<std::path::PathBuf>, broker: Broker) -> Registry {
        Registry::with_limit(home, broker, DEFAULT_MAX_SESSIONS)
    }

    pub fn with_limit(
        home: impl Into<std::path::PathBuf>,
        broker: Broker,
        max_sessions: usize,
    ) -> Registry {
        let registry = Registry {
            inner: Arc::new(Inner { broker: broker.clone(), ..Inner::default() }),
            broker,
            home: home.into(),
            max_sessions: max_sessions.max(1),
            slots_held_by_memory: false,
            lifecycle: super::state::Lifecycle::running(),
        };
        if !crate::sandbox::spawn::Sandbox::available() {
            let paths = crate::config::load::Paths::discover_under(&registry.home, &registry.home);
            let enabled = crate::config::load(&paths).as_ref().map(crate::sandbox::enabled_in_config).unwrap_or(true);
            let notice = if enabled {
                crate::sandbox::landlock::isolation_notice(crate::sandbox::landlock::abi())
            } else {
                crate::sandbox::OPERATOR_DISABLED_NOTICE
            };
            crate::daemon::log::note(&crate::storage::Layout::at(&registry.home), notice);
            crate::output::tell_whoever_acted(notice);
        }
        let _ = registry.inner.started.set(Instant::now());
        let counted = Arc::downgrade(&registry.inner);
        crate::agents::inflight::daemon_holds(
            &registry.home,
            registry.max_sessions,
            Box::new(move || {
                counted.upgrade().map_or(0, |inner| {
                    let adopted = inner.agent_workers.lock().unwrap_or_else(|e| e.into_inner());
                    inner
                        .sessions
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .values()
                        .filter(|s| holds_a_slot(s) && !adopted.contains(&s.id))
                        .count()
                })
            }),
        );
        registry.broker.announce_to(Arc::new(TellTheClients {
            sessions: Arc::downgrade(&registry.inner),
            home: registry.home.clone(),
            moves_after: A_QUESTION_MOVES_AFTER,
        }));
        daemon_registries().lock().unwrap_or_else(|e| e.into_inner()).insert(registry.home.clone(), (Arc::downgrade(&registry.inner), registry.max_sessions, registry.lifecycle.clone()));
        registry
    }

    pub fn following_lifecycle(mut self, lifecycle: super::state::Lifecycle) -> Registry {
        self.lifecycle = lifecycle;
        daemon_registries().lock().unwrap_or_else(|e| e.into_inner()).insert(self.home.clone(), (Arc::downgrade(&self.inner), self.max_sessions, self.lifecycle.clone()));
        self
    }

    pub(crate) fn in_this_process(home: &std::path::Path) -> Option<Self> {
        let held = daemon_registries().lock().unwrap_or_else(|e| e.into_inner());
        let (weak, max_sessions, lifecycle) = held.get(home)?;
        let inner = weak.upgrade()?;
        Some(Self { broker: inner.broker.clone(), inner, home: home.to_path_buf(), max_sessions: *max_sessions, slots_held_by_memory: false, lifecycle: lifecycle.clone() })
    }

    pub(crate) fn wake_io(&self, id: &str) -> Result<SocketIo, String> {
        self.get(id).map(SocketIo::new).ok_or_else(|| format!("The daemon no longer holds wake session {id}; the operator can inspect its log and retry after restarting the daemon."))
    }

    pub fn broker(&self) -> &Broker {
        &self.broker
    }

    pub fn what_the_daemon_is_doing(&self) -> Value {
        let mut by_state: std::collections::BTreeMap<String, u64> = std::collections::BTreeMap::new();
        for row in self.list() {
            let state = row.get("state").and_then(Value::as_str).unwrap_or("unknown").to_string();
            *by_state.entry(state).or_default() += 1;
        }
        json!({
            "state": self.lifecycle.get().to_string(),
            "pid": std::process::id(),
            "uptime_secs": self.inner.started.get().map_or(0, |at| at.elapsed().as_secs()),
            "active_sessions": self.active_count(),
            "detached_sessions": self.detached_count(),
            "sessions_by_state": by_state,
            "memory_rss_kb": resident_kb(),
            "held_out": self.held_out_now(),
            "config_path": crate::config::load::user_layer_file(self.home()).display().to_string(),
            "warnings": self.warnings_now(),
            "tool_cgroups": crate::sandbox::cgroup::status().as_reported(),
        })
    }

    pub(crate) fn warnings_now(&self) -> Vec<String> {
        self.inner.disk.low_now().into_iter().chain(super::platform_pairing::operator_notices(self.home())).chain(super::space::log_lines_not_written()).chain(crate::projects::credentials::what_the_redactor_may_have_missed()).chain(super::dashboard::why_not_on_the_home_network()).chain(self.inner.restart_notices.lock().unwrap_or_else(|why| why.into_inner()).clone()).collect()
    }

    pub(crate) fn look_at_the_disk(&self, free: Option<u64>, floor_mb: u64) -> Option<super::space::Crossing> {
        self.inner.disk.look(self.home(), free, floor_mb)
    }

    fn held_out_now(&self) -> Vec<String> {
        let layout = crate::storage::Layout::at(self.home());
        let roots = match crate::config::load_for_the_daemon(self.home()) {
            Ok(config) => crate::storage::stores::Roots::resolve(&layout, &config),
            Err(_) => crate::storage::stores::Roots::under_home(&layout),
        };
        let sessions = self.inner.held_out.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let read_now = super::stores_that_do_not_read_by_store(&roots);
        let mut held = self.inner.held_out_stores.lock().unwrap_or_else(|e| e.into_inner());
        held.retain(|(store, _, policy)| {
            read_now.iter().any(|(found, _)| found == store)
                || !super::a_held_out_store_opens(&layout, &roots, *store, *policy)
        });
        let held_stores: Vec<(crate::storage::stores::Store, String)> = held.iter().map(|(store, said, _)| (*store, said.clone())).collect();
        drop(held);
        sessions
            .into_iter()
            .chain(held_stores.iter().map(|(_, said)| said.clone()))
            .chain(read_now.into_iter().filter(|(store, _)| !held_stores.iter().any(|(kept, _)| kept == store)).map(|(_, said)| said))
            .collect()
    }

    pub fn hold_held_out_store(&self, store: crate::storage::stores::Store, said: String, policy: crate::storage::perms::Policy) {
        self.inner.held_out_stores.lock().unwrap_or_else(|e| e.into_inner()).push((store, said, policy));
    }

    pub fn hold_held_out(&self, said: String) {
        self.inner.held_out.lock().unwrap_or_else(|e| e.into_inner()).push(said);
    }

    pub fn hold_recovery_notice(&self, notice: String) {
        *self.inner.recovery_notice.lock().unwrap_or_else(|e| e.into_inner()) = Some(notice);
    }

    pub fn take_recovery_notice(&self) -> Option<String> {
        self.inner.recovery_notice.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    pub fn tell_every_attached_client(&self, line: &str) {
        let sessions: Vec<Arc<Session>> = self.inner.sessions.lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
        for session in sessions {
            session.broadcast_output(format!("{line}\r\n").as_bytes());
        }
    }

    pub(crate) fn listed_projects(&self) -> Arc<ListedProjects> {
        let layout = crate::storage::Layout::at(&self.home);
        crate::projects::identity::settled_before_stamping(&self.home);
        let stamp = |path: &std::path::Path| std::fs::metadata(path).ok().and_then(|held| held.modified().ok().map(|at| (at, held.len())));
        let mut held = self.inner.listed_projects.lock().unwrap_or_else(|e| e.into_inner());
        let unrecorded = held.as_ref().map(|(seen, _)| seen.3.iter().map(|(events, _)| (events.clone(), stamp(events))).collect()).unwrap_or_default();
        let key: ListedKey = (
            [crate::projects::KNOWN_FILE, crate::projects::CLOSED_FILE, crate::projects::REMOVED_FILE].map(|file| stamp(&self.home.join(file))),
            stamp(&layout.sessions()).map(|(at, _)| at),
            self.inner.sessions.lock().unwrap_or_else(|e| e.into_inner()).len(),
            unrecorded,
        );
        if let Some((seen, listed)) = held.as_ref()
            && *seen == key
        {
            return Arc::clone(listed);
        }
        #[cfg(test)]
        PROJECT_LISTS_BUILT.with(|count| count.set(count.get() + 1));
        let folders: Vec<String> = std::fs::read_dir(layout.sessions())
            .map(|entries| entries.filter_map(Result::ok).map(|entry| entry.file_name().to_string_lossy().to_string()).collect())
            .unwrap_or_default();
        let before: Vec<(String, Option<(std::time::SystemTime, u64)>)> = folders.into_iter().map(|id| { let at = stamp(&layout.session_events(&id)); (id, at) }).collect();
        let (sessions, _) = super::sessionctl::session_rows_and_unread(&layout, self, true);
        let counted: std::collections::HashSet<&str> = sessions.iter().filter(|row| row.get("project").and_then(serde_json::Value::as_str).is_some_and(|path| !path.is_empty())).filter_map(|row| row.get("session_id").and_then(serde_json::Value::as_str)).collect();
        let unrecorded: Vec<(std::path::PathBuf, Option<(std::time::SystemTime, u64)>)> = before.into_iter().filter(|(id, _)| !counted.contains(id.as_str())).map(|(id, at)| (layout.session_events(&id), at)).collect();
        let held_by_id = match crate::projects::removed_projects(layout.root()) {
            Ok(removed) => crate::projects::known_projects(layout.root())
                .into_iter()
                .filter(|path| !removed.iter().any(|gone| gone == path || std::fs::canonicalize(path).is_ok_and(|path| &path == gone)))
                .collect(),
            Err(_) => Vec::new(),
        };
        let listed: Arc<ListedProjects> = Arc::new(
            held_by_id
                .into_iter()
                .map(|path| { let canonical = std::fs::canonicalize(&path).ok(); (path, canonical) })
                .collect(),
        );
        *held = Some(((key.0, key.1, key.2, unrecorded), Arc::clone(&listed)));
        listed
    }

    pub(crate) fn is_a_project_it_knows(&self, root: &std::path::Path) -> bool {
        self.listed_projects().iter().any(|(written, canonical)| written == root || canonical.as_deref() == Some(root))
    }

    pub(crate) fn board_read(&self, root: &std::path::Path) {
        let mut boards = self.inner.boards.lock().unwrap_or_else(|e| e.into_inner());
        boards.retain(|held| held != root);
        boards.push(root.to_path_buf());
        while boards.len() > BOARDS_WATCHED {
            boards.remove(0);
        }
    }

    pub(crate) fn boards(&self) -> Vec<std::path::PathBuf> {
        let mut out: Vec<std::path::PathBuf> = self
            .inner
            .boards
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect();
        for session in self.inner.sessions.lock().unwrap_or_else(|e| e.into_inner()).values() {
            let root = std::path::PathBuf::from(&session.project_path);
            if !out.contains(&root) {
                out.push(root);
            }
        }
        out
    }

    pub(crate) fn watch_page_list(&self, outbox: &Arc<super::browser::Outbox>) {
        let mut pages = self.inner.page_lists.lock().unwrap_or_else(|e| e.into_inner());
        pages.retain(|page| page.strong_count() > 0);
        let page = Arc::downgrade(outbox);
        if !pages.iter().any(|held| held.ptr_eq(&page)) { pages.push(page); }
    }

    pub(crate) fn sessions_changed(&self) {
        let layout = crate::storage::Layout::at(&self.home);
        std::thread::spawn(move || crate::cli::team_cmd::land_held_updates(&layout));
        let pages: Vec<_> = self.inner.page_lists.lock().unwrap_or_else(|e| e.into_inner())
            .iter().filter_map(std::sync::Weak::upgrade).collect();
        let frame = super::protocol::encode(&super::protocol::ServerMessage::SessionsChanged.to_json());
        for page in pages { page.push(frame.clone()); }
    }

    pub(crate) fn pages_but_a_devices_own_hear(&self, device: &str, message: &super::protocol::ServerMessage) {
        let pages: Vec<_> = self.inner.page_lists.lock().unwrap_or_else(|e| e.into_inner())
            .iter().filter_map(std::sync::Weak::upgrade).filter(|page| page.device().as_deref() != Some(device)).collect();
        let frame = super::protocol::encode(&message.to_json());
        for page in pages { page.push(frame.clone()); }
    }

    pub(crate) fn while_settings_are_written(&self) -> std::sync::MutexGuard<'_, Option<u64>> {
        self.inner.settings_being_written.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn pages_hear(&self, message: &super::protocol::ServerMessage) {
        let pages: Vec<_> = self.inner.page_lists.lock().unwrap_or_else(|e| e.into_inner())
            .iter().filter_map(std::sync::Weak::upgrade).collect();
        let frame = super::protocol::encode(&message.to_json());
        for page in pages { page.push(frame.clone()); }
    }

    pub fn home(&self) -> &std::path::Path {
        &self.home
    }

    pub fn killed_by_the_operator(&self, id: &str) -> Option<Option<String>> {
        let session = self.get(id)?;
        (session.stopped() && !session.shutdown_detached.load(Ordering::SeqCst))
            .then(|| session.kill_reason.lock().unwrap_or_else(|e| e.into_inner()).take())
    }

    pub fn surfaces_of(&self, id: &str) -> Vec<String> {
        let Some(session) = self.get(id) else {
            return Vec::new();
        };
        let clients = session.clients.lock().unwrap_or_else(|e| e.into_inner());
        let mut said: Vec<String> = clients
            .iter()
            .filter(|client| client.sink.asks_a_person() || client.is_a_page())
            .map(|client| {
                let what = client.sink.reached_from().unwrap_or_else(|| match in_control_kind(client) {
                    "browser" => "the dashboard in a web browser".to_string(),
                    "terminal" => "a terminal on this machine".to_string(),
                    _ => "a program on this machine".to_string(),
                });
                match client.role() {
                    Role::Interactive => format!("{what} (in control)"),
                    _ => format!("{what} (watching)"),
                }
            })
            .collect();
        said.dedup();
        said
    }

    fn descendants_of(&self, id: &str) -> Vec<Arc<Session>> {
        let layout = crate::storage::Layout::at(self.home());
        let live: Vec<(String, Arc<Session>)> = self.inner.sessions.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(held, session)| (held.clone(), Arc::clone(session))).collect();
        live.into_iter()
            .filter(|(held, _)| held != id)
            .filter(|(held, _)| {
                let mut at = held.clone();
                for _ in 0..super::conn::MOST_GENERATIONS {
                    match crate::session::Meta::read(&layout, &at).and_then(|meta| meta.parent_session) {
                        Some(parent) if parent == id => return true,
                        Some(parent) => at = parent,
                        None => return false,
                    }
                }
                false
            })
            .map(|(_, session)| session)
            .collect()
    }

    fn withdraw_rebel_with_its_descendants(&self, id: &str, session: &Session, operator: &str, completed: Option<std::sync::mpsc::Sender<Result<(), String>>>) {
        session.withdraw_rebel(operator, completed);
        self.rebel_off_in_the_descendants_of(id, operator);
    }

    pub fn rebel_off_in_the_descendants_of(&self, id: &str, operator: &str) {
        for child in self.descendants_of(id) {
            child.queue_revocation(crate::cli::ui::screen::Revoked::RebelOfTheParent, operator, None);
        }
    }

    fn get(&self, id: &str) -> Option<Arc<Session>> {
        self.inner
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .cloned()
    }

    pub fn start(
        &self,
        project_path: &str,
        first_client: Option<(View, Arc<dyn Sink>, u16, u16)>,
        first_task: Option<String>,
    ) -> Result<String, String> {
        let task = first_task.map(|text| FirstTask { text, from_the_operator: true });
        self.start_or_resume(project_path, None, None, first_client, task, None)
    }

    pub fn start_in_mode(&self, project_path: &str, first_task: Option<String>, mode: Option<String>) -> Result<String, String> {
        let task = first_task.map(|text| FirstTask { text, from_the_operator: true });
        let asked = crate::daemon::protocol::Asked { mode, ..crate::daemon::protocol::Asked::default() };
        self.start_or_resume_asked(project_path, None, None, None, task, None, &asked)
    }

    pub fn start_for_a_client(&self, project_path: &str, task: Option<String>) -> Result<String, String> {
        let task = task.map(|text| FirstTask { text, from_the_operator: false });
        self.start_or_resume(project_path, None, None, None, task, None)
    }

    pub fn start_asked(
        &self,
        project_path: &str,
        model: &str,
        first_client: Option<(View, Arc<dyn Sink>, u16, u16)>,
        asked: &crate::daemon::protocol::Asked,
    ) -> Result<String, String> {
        if !project_path.trim().is_empty() {
            return self.start_or_resume_asked(project_path, None, None, first_client, None, Some(model), asked);
        }
        let folder = super::workspace::a_folder_for_a_session_with_no_project()?;
        let started = self.start_or_resume_asked(&folder.to_string_lossy(), None, None, first_client, None, Some(model), asked);
        if started.is_err() {
            let _ = std::fs::remove_dir(&folder);
        }
        started
    }

    fn start_or_resume(
        &self,
        project_path: &str,
        resume: Option<&str>,
        client_id: Option<u64>,
        first_client: Option<(View, Arc<dyn Sink>, u16, u16)>,
        first_task: Option<FirstTask>,
        model: Option<&str>,
    ) -> Result<String, String> {
        let asked = crate::daemon::protocol::Asked::default();
        self.start_or_resume_asked(
            project_path,
            resume,
            client_id,
            first_client,
            first_task,
            model,
            &asked,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn start_or_resume_asked(
        &self,
        project_path: &str,
        resume: Option<&str>,
        client_id: Option<u64>,
        first_client: Option<(View, Arc<dyn Sink>, u16, u16)>,
        first_task: Option<FirstTask>,
        model: Option<&str>,
        asked: &crate::daemon::protocol::Asked,
    ) -> Result<String, String> {
        let _entry = self.admit_request(Some(HeldRequest::Start {
            project: project_path.to_string(), resume: resume.map(str::to_string), model: model.map(str::to_string), asked: asked.clone(), first_task: first_task.clone(), task: None, principal: None,
        }))?;
        let model = model.map(str::trim).filter(|id| !id.is_empty());
        let mut asked = asked.clone();
        if let Some(id) = resume {
            asked.agent = crate::session::chosen::the_agent_a_resume_runs_as(&crate::storage::Layout::at(&self.home), id, asked.agent.as_deref())?;
        }
        let (cwd, _) = super::workspace::resolved(project_path)
            .map_err(|refusal| refusal.told())?;
        let (already_waiting, waits, reservation, place) = {
            let _admission = self.inner.admission.lock().unwrap_or_else(|e| e.into_inner());
            if !self.lifecycle.accepting() {
                return Err("The daemon is shutting down and is not starting new sessions.".into());
            }
            let already_waiting = self
                .inner
                .waiting_for_a_slot
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .filter(|held| holds_its_place(held, &self.inner))
                .count();
            let no_room = self.no_slot_for_a_parent();
            let waits = no_room.is_some() || already_waiting > 0;
            if waits && resume.is_some() {
                return Err(no_room.unwrap_or_else(|| format!(
                    "{already_waiting} new sessions are already waiting for a slot in this daemon, \
                     and a resumed session cannot wait behind them. Resume it when they have started."
                )));
            }
            let reservation = Reservation::take(self, !waits, resume)?;
            let place = QueuePlace::hold(self, waits);
            (already_waiting, waits, reservation, place)
        };

        let update_guard = asked.agent.as_deref().map(|name| crate::agents::index::update_lock(&crate::storage::Layout::at(&self.home), name)).transpose()?;
        if let Some(name) = asked.agent.as_deref()
            && crate::agents::index::state_of(&crate::storage::Layout::at(&self.home), name)? == crate::agents::lifecycle::State::Updating {
                return Err(format!("`{name}` has an update held or running. Retry after `resolute agent status {name}` says it has landed."));
            }
        let agent = match asked.agent.as_deref() {
            Some(name) => Some(crate::cli::agent::agent_for_a_daemon_session(
                &self.home,
                name,
                &crate::cli::run::RunOptions {
                    model: model.map(str::to_string),
                    mode: asked.mode.clone(),
                    skills: asked.skills.clone(),
                    max_turns: asked.max_turns,
                    timeout_sec: asked.timeout_sec,
                    ..Default::default()
                },
            )?),
            None => None,
        };
        let agent_held = match agent.as_ref() {
            Some(agent) => {
                Some(reserve_agent_slot(&self.home, &agent.name, agent.runtime.max_concurrent_sessions)?)
            }
            None => None,
        };
        let layout = crate::storage::Layout::at(&self.home);
        let working = match resume {
            Some(id) => std::path::PathBuf::from(crate::session::Meta::read_logged(&layout, id)
                .ok_or_else(|| format!("Session {id} was not found."))?.project_path),
            None => match agent.as_ref() {
                Some(agent) if super::workspace::check_for_session(&self.home, &cwd.to_string_lossy()).is_err() => {
                    crate::agents::identity::folder_it_works_in(&layout, agent, &cwd)?
                }
                _ => cwd,
            },
        };
        let checked = super::workspace::check_for_session(&self.home, &working.to_string_lossy())
            .map_err(|refusal| refusal.told())?;
        let cwd = std::path::PathBuf::from(checked.path);
        let entering = crate::projects::lifecycle::admit_into(&self.home, &cwd, crate::projects::lifecycle::Entry::Session)?;
        if let Some(mode) = asked.mode.as_deref() {
            crate::cli::agent::refuse_a_mode_not_installed(&self.home, &cwd, mode)?;
        }
        #[cfg(test)]
        {
            let before = self.inner.before_preparation.lock().unwrap().clone();
            if let Some(before) = before { before(&cwd); }
        }
        let mut prepared = crate::cli::agent::prepare_for_a_daemon_session(
            &self.home,
            &cwd,
            if waits { None } else { resume },
            agent.as_ref(),
            asked.mode.as_deref(),
            &asked.yes_fs_read,
            &asked.skills,
            waits,
            model,
        )
        .map_err(|failure| failure.message)?;
        drop(update_guard);
        prepared.hold_to_what_was_asked(asked.max_turns, asked.timeout_sec);
        if first_client.is_none() && first_task.as_ref().is_some_and(|task| task.from_the_operator) {
            prepared.run_unattended();
        }
        match asked.mode.as_deref() {
            Some(mode) => {
                let said = prepared.activate_mode(mode)?;
                prepared.agent_notices.push(said);
            }
            None => match agent.as_ref().and_then(|agent| agent.runtime.mode.clone()) {
                Some(mode) => {
                    let said = prepared.activate_mode(&mode).unwrap_or_else(|message| message);
                    prepared.agent_notices.push(said);
                }
                None => {
                    if let Some(notice) = prepared.default_mode_not_installed() { prepared.agent_notices.push(notice); }
                    if let Some(mode) = prepared.default_mode() {
                        let _ = prepared.activate_default_mode(&mode);
                    }
                }
            },
        }
        if let Some(agent) = &agent {
            prepared.agent_notices.insert(0, crate::cli::agent::running_as(agent));
        }
        if waits {
            let mut payload = serde_json::Map::new();
            payload.insert("limit_type".into(), json!(if self.slots_held_by_memory { "daemon_memory" } else { "max_sessions" }));
            let sessions = |n: usize| format!("{n} {}", if n == 1 { "session" } else { "sessions" });
            payload.insert("limit_value".into(), json!(sessions(self.max_sessions)));
            payload.insert("current_value".into(), json!(format!("{} running, {already_waiting} waiting", sessions(self.active_count()))));
            payload.insert("action_taken".into(), json!("session_paused"));
            let _ = prepared.session.record("resource_limit_hit", payload);
        }
        if let Some(route) = self
            .inner
            .elicit_to
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            prepared.elicit_through(route);
        }
        let id = prepared.session_id().to_string();
        prepared.own_by_daemon(self.broker.clone());
        let killed = Arc::new(AtomicBool::new(false));
        let turn_cancel = Arc::new(AtomicBool::new(false));
        prepared.cancel_calls_on(Arc::clone(&killed));
        let ending = Arc::new(AtomicBool::new(false));
        prepared.end_turns_on(Arc::clone(&ending));

        let events_to = Arc::new(Mutex::new(None::<Arc<Session>>));
        let (cols, rows) = first_client
            .as_ref()
            .map(|(_, _, c, r)| (*c, *r))
            .unwrap_or((80, 24));
        let session = Arc::new(Session {
            id: id.clone(),
            project_path: cwd.display().to_string(),
            project_identity: the_folder_identity(&cwd),
            model: Mutex::new(
                prepared
                    .menu
                    .models
                    .get(prepared.menu.model)
                    .cloned()
                    .unwrap_or_else(|| "unconfigured".to_string()),
            ),
            fell_back_to: Mutex::new(None),
            headless_parent: None,
            started: Instant::now(),
            began_epoch: prepared.session.began_epoch(),
            state: Mutex::new(match waits {
                true => crate::session::state::State::Queued,
                false => crate::session::state::State::Running,
            }),
            worked_to: Mutex::new(None),
            state_since: Mutex::new(Instant::now()),
            clients: Mutex::new(Vec::new()),
            input: Mutex::new(Input::default()), terminal_preamble: Mutex::new(Vec::new()),
            ready: Condvar::new(),
            unanswered: Mutex::new(None), kill_reason: Mutex::new(None),
            size: Mutex::new((cols, rows)),
            turns: AtomicU64::new(prepared.session.turns()),
            last_turn: LastTurn::default(),
            model_error: prepared.model_error().map(str::to_string),
            offered: Mutex::new(None),
            mcp_offered: Mutex::new(None),
            finished: AtomicBool::new(false),
            killed: Arc::clone(&killed),
            turn_cancel,
            stopping: Mutex::new(()),
            shutdown_detached: AtomicBool::new(false),
            starting_client: AtomicU64::new(NO_FIRST_CLIENT),
            stopped_by: AtomicU64::new(NO_FIRST_CLIENT),
            held_by: Mutex::new(None),
            ending,
            teardown: Mutex::new(()),
            first_client_id: AtomicU64::new(NO_FIRST_CLIENT),
            modes: Mutex::new(prepared.menu.active_modes.clone()),
            models_it_can_serve: prepared.menu.models.clone(),
            external: Mutex::new(VecDeque::new()),
            revocations: Mutex::new(VecDeque::new()),
            external_waiting: Mutex::new(HashMap::new()), relay_limits: Mutex::new(HashMap::new()),
            scrollback: Mutex::new(Scrollback::default()), plain_scrollback: Mutex::new(Scrollback::default()), readouts: Mutex::new(None), asking: AtomicBool::new(false), input_waiting: AtomicBool::new(false), answer_awaited: AtomicBool::new(false), question: AtomicU64::new(0), answer_is_secret: AtomicBool::new(false), answer_needs: AtomicU8::new(super::levels::Level::Write as u8), a_canary_reported: AtomicBool::new(false), at_the_prompt: AtomicBool::new(false), chats_waiting: Mutex::new(VecDeque::new()), chats_taken: Mutex::new(HashMap::new()), prompt_entries: AtomicU64::new(0),
        });

        if let Some((view, sink, _, _)) = first_client {
            let client_id = client_id
                .unwrap_or_else(|| self.inner.next_client_id.fetch_add(1, Ordering::SeqCst));
            session.first_client_id.store(client_id, Ordering::SeqCst);
            let role = if control_level(sink.as_ref(), &self.home) >= super::levels::Level::Write { Role::Interactive } else { Role::ReadOnly };
            let client = Arc::new(Client {
                id: client_id,
                view,
                role: Mutex::new(role),
                told_it_cannot_type: AtomicBool::new(false), control_taken: AtomicBool::new(false),
                permissions_replayed: Mutex::new(Default::default()),
                sink,
            });
            client.send(&ServerMessage::Attached {
                session_id: id.clone(),
                role,
                state: session.state().as_str().to_string(),
            });
            session
                .clients
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(client);
        }

        *events_to.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&session));
        let relay = Arc::clone(&events_to);
        prepared.observe_events(Box::new(move |event| {
            let guard = relay.lock().unwrap_or_else(|e| e.into_inner());
            let Some(session) = guard.as_ref() else {
                return;
            };

            if session.follow_the_model(event) {
                session.broadcast_all(&ServerMessage::Changed {
                    session_id: session.id.clone(),
                });
            }
            match event.event_type.as_str() {
                "session_state_change" => {
                    if let Some(to) = event
                        .payload
                        .get("to_state")
                        .and_then(Value::as_str)
                        .and_then(crate::session::state::State::parse)
                    {
                        session.mirror_state(to);
                    }
                }
                "model_turn" => {
                    if let Some(turn) = event.payload.get("turn").and_then(Value::as_u64) {
                        session.turns.store(turn, Ordering::SeqCst);
                    }
                }
                "mode_change" => {
                    if let Some(stack) = event.payload.get("stack").and_then(Value::as_array) {
                        *session.modes.lock().unwrap_or_else(|e| e.into_inner()) = stack
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect();
                        session.broadcast_all(&ServerMessage::Changed {
                            session_id: session.id.clone(),
                        });
                    }
                }
                _ => {}
            }

            let value = serde_json::from_str(&event.to_json()).unwrap_or(Value::Null);
            if event.event_type == "tool_result" {
                session.settle_external(&value["payload"]);
            }
            session.broadcast_event(value);
        }));

        {
            let _admission = self.inner.admission.lock().unwrap_or_else(|e| e.into_inner());
            if !self.lifecycle.accepting() {
                return Err("The daemon began shutting down while this session was being prepared, so it was not started.".into());
            }
            self.inner
                .sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(id.clone(), Arc::clone(&session));
            place.becomes(&id);
            drop(reservation);
            drop(entering);
        }

        prepared.publish_tools_to(Arc::new(OfferedTools(Arc::clone(&session))));

        let registry = self.clone();
        let handle = Arc::clone(&session);
        std::thread::Builder::new()
            .name(format!("session-{id}"))
            .spawn(move || {
                let _counted_against_the_agent = agent_held;
                registry.run_session(handle, prepared, first_task)
            })
            .map_err(|e| format!("cannot start a thread for the session: {e}"))?;
        self.sessions_changed();
        Ok(id)
    }

    fn agent_sessions_outside_the_registry(&self) -> usize {
        let registered = self.inner.agent_workers.lock().unwrap_or_else(|e| e.into_inner()).len();
        crate::agents::inflight::agent_sessions_under(&self.home).saturating_sub(registered)
    }

    fn no_slot_for_a_parent(&self) -> Option<String> {
        let reserved = self.inner.being_prepared.lock().unwrap_or_else(|e| e.into_inner()).0;
        let sessions = self.inner.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let live = reserved + sessions.values().filter(|s| holds_a_slot(s)
            && (CHILDREN_COUNT_TOWARD_SESSION_LIMIT || s.headless_parent.is_none())).count();
        let parents = reserved + sessions.values().filter(|s| holds_a_slot(s) && s.headless_parent.is_none()).count();
        drop(sessions);
        let live = live + self.agent_sessions_outside_the_registry();
        if CHILDREN_COUNT_TOWARD_SESSION_LIMIT && self.max_sessions > 1 && parents >= self.max_sessions - 1 {
            return Some(format!("This daemon reserves one of its {} session slots for children. It already has {parents} parent sessions; end one before starting another parent, or raise daemon.max_concurrent_sessions (and daemon.total_memory_budget_mb, if it is what holds the slots down). The manual explains this under \"When a session or worker cannot start\".", self.max_sessions));
        }
        if live >= self.max_sessions {
            return Some(format!(
                "This daemon is already running {live} sessions, which is its limit: \
                 `daemon.max_concurrent_sessions`, or fewer when \
                 `daemon.total_memory_budget_mb` divided by `daemon.session_memory_budget_mb` \
                 is smaller. End one with `resolute kill <id>`, or raise the limit. The manual explains this under \"When a session or worker cannot start\"."
            ));
        }
        None
    }

    pub fn admission_notice(&self, id: &str) -> Option<String> {
        let ahead = self.sessions_ahead_of(id)?;
        let held = self.inner.sessions.lock().unwrap_or_else(|e| e.into_inner()).values().filter(|session| holds_a_slot(session)).count();
        let held = held + self.agent_sessions_outside_the_registry();
        Some(format!("Session queued: this daemon has {} session {}{}, {held} held by live sessions, and {ahead} {} queued ahead of you. It starts when a session ends and its place is free. `resolute sessions` shows them; `resolute end <id>` frees a live session's place; `resolute kill {id}` withdraws this queued session.{}", self.max_sessions, if self.max_sessions == 1 { "place" } else { "places" }, if CHILDREN_COUNT_TOWARD_SESSION_LIMIT && self.max_sessions > 1 { ", one of them kept for child sessions" } else { "" }, if ahead == 1 { "session" } else { "sessions" }, idle_place_notice(&self.inner)))
    }

    pub fn sessions_ahead_of(&self, id: &str) -> Option<usize> {
        self.inner
            .waiting_for_a_slot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|held| holds_its_place(held, &self.inner) || *held == id)
            .position(|waiting| waiting == id)
    }

    fn wait_for_a_slot<T: crate::cli::ui::screen::Io>(
        &self,
        session: &Arc<Session>,
        prepared: &mut crate::cli::agent::Prepared,
        screen: &mut crate::cli::ui::screen::Screen<T>,
    ) -> bool {
        let Some(notice) = self.admission_notice(&session.id) else {
            return true;
        };
        let _ = screen.notice(&notice);
        loop {
            let withdrawn = session.killed.load(Ordering::SeqCst) || session.ending.load(Ordering::SeqCst) || !self.lifecycle.accepting();
            {
                let _admission = self.inner.admission.lock().unwrap_or_else(|e| e.into_inner());
                let mut waiting = self.inner.waiting_for_a_slot.lock().unwrap_or_else(|e| e.into_inner());
                if withdrawn {
                    waiting.retain(|held| held != &session.id);
                } else if !session.ending.load(Ordering::SeqCst)
                    && waiting.iter().find(|held| holds_its_place(held, &self.inner)) == Some(&session.id)
                    && self.no_slot_for_a_parent().is_none()
                {
                    waiting.retain(|held| held != &session.id);
                    drop(waiting);
                    if let Err(why) = prepared.take_the_freed_slot() {
                        let _ = screen.error(&format!("A slot opened but the session could not take it: {why}"));
                        session.stop_for_good();
                        return false;
                    }
                    self.sessions_changed();
                    return true;
                }
            }
            if withdrawn {
                if session.ending.load(Ordering::SeqCst) {
                    session.stop_for_good();
                } else if session.withdraw_for_shutdown() {
                    let _ = screen.notice(&format!(
                        "The daemon is shutting down before a place opened, so nothing this session was asked to do was run. It is left detached: `resolute resume {}` starts it once the daemon is back.",
                        session.id
                    ));
                }
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn run_session(
        &self,
        session: Arc<Session>,
        mut prepared: crate::cli::agent::Prepared,
        first_task: Option<FirstTask>,
    ) {
        use crate::cli::ui::screen::Screen;
        use crate::cli::ui::Paint;

        let _registry_scope = WorkerRegistry::enter(self.clone());
        let mut processes = crate::sandbox::kill::session_processes_scoped(&session.id);

        let paint = Paint::On;
        let mut screen = Screen::at(
            SocketIo::new(Arc::clone(&session)),
            prepared.menu.clone(),
            prepared.readouts.clone(),
            paint,
            self.home.clone(),
        );
        screen.markdown = prepared.display_options(screen.width(), paint);
        screen.thresholds = prepared.paste_thresholds();
        let _ = screen.draw_header(env!("CARGO_PKG_VERSION"));
        prepared.tell_the_startup_notices(&mut screen);

        let from_the_operator = first_task.as_ref().is_none_or(|task| task.from_the_operator);
        let ended = match self.wait_for_a_slot(&session, &mut prepared, &mut screen) {
            true => crate::cli::agent::drive(
                &mut screen,
                &mut prepared,
                first_task.map(|task| task.text),
                from_the_operator,
            ),
            false => crate::cli::agent::Ended::Left,
        };
        session.last_turn.settle(crate::cli::agent::the_run_did_not_answer(&prepared));
        let pickup = self.claim_session_pickup(&session.id);
        let _settling = pickup.lock().unwrap_or_else(|e| e.into_inner());
        let _winding_down = session.teardown.lock().unwrap_or_else(|e| e.into_inner());
        let stopped = session.stopped();
        let by_shutdown = stopped && session.shutdown_detached.load(Ordering::SeqCst);
        let ended = if by_shutdown { crate::cli::agent::Ended::Left } else { ended };
        let halted_by = if stopped && !by_shutdown {
            Some(crate::sandbox::kill::Trigger::OperatorKill)
        } else if matches!(ended, crate::cli::agent::Ended::Deliberately)
            && prepared.is_unattended()
            && !session.ending.load(Ordering::SeqCst)
        {
            Some(crate::sandbox::kill::Trigger::TaskComplete)
        } else if matches!(ended, crate::cli::agent::Ended::Deliberately) {
            Some(crate::sandbox::kill::Trigger::OperatorEnd)
        } else {
            None
        };
        prepared.tell_the_ending_notices(&mut screen);
        prepared.release_servers();
        let unanswered = session.unanswered.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(why) = unanswered.as_ref() {
            let mut payload = serde_json::Map::new();
            payload.insert("source".into(), json!("other"));
            payload.insert("message".into(), json!(why));
            payload.insert(
                "context".into(),
                json!({"subsystem": "daemon", "cause": crate::sandbox::grants::UNATTENDED_PERMISSION_UNANSWERED}),
            );
            payload.insert("recoverable".into(), json!(false));
            let recorded = prepared.session.record("error", payload);
            if let Err(err) = recorded {
                super::log::fault(prepared.session.layout(), &format!("{why} The error could not be recorded: {err}"));
            }
            if let Err(err) = prepared.session.end_saying(
                crate::session::state::State::Failed,
                crate::session::state::Reason::Error,
                crate::sandbox::grants::UNATTENDED_PERMISSION_UNANSWERED,
            ) {
                super::log::fault(prepared.session.layout(), &format!("{why} The session could not be closed: {err}"));
            }
            super::log::fault(prepared.session.layout(), why);
        }
        if halted_by.is_none()
            && unanswered.is_none()
            && (!self.lifecycle.accepting() || by_shutdown)
            && matches!(ended, crate::cli::agent::Ended::Left)
        {
            let _ = prepared
                .session
                .detach(crate::session::state::Reason::GracePeriodExpired);
        }
        let reason_given = session.kill_reason.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let (Some(crate::sandbox::kill::Trigger::OperatorKill), Some(reason)) = (halted_by.as_ref(), reason_given) {
            prepared.session.killed_because(&reason);
        }
        crate::tools::pending::cancel_owner(&session.id);
        let _ = crate::cli::agent::finish_as(&mut prepared, ended.clone(), halted_by.as_ref());
        let parting = crate::cli::agent::parting_words(&prepared.session);
        let _ = screen.goodbye(&parting);
        screen.tell_a_watching_page(&parting);
        let recorded = prepared.session.state();
        drop(prepared);

        session.abandon_external();
        let final_state = match recorded.is_terminal() {
            true => recorded,
            false => unanswered.as_ref().map(|_| crate::session::state::State::Failed).or_else(|| halted_by
                .as_ref()
                .map(crate::sandbox::kill::Trigger::final_state))
                .unwrap_or(crate::session::state::State::Detached),
        };
        session.set_state(final_state);
        if final_state.is_terminal() {
            self.inner
                .sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&session.id);
        } else {
            self.inner
                .detached
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(session.id.clone());
        }
        if final_state.is_terminal() {
            let pending = {
                let mut input = session.input.lock().unwrap_or_else(|e| e.into_inner());
                let input_id = input.identities.front().map(|(_, id)| id.clone()).unwrap_or_else(new_input_id);
                input.identities.clear();
                let bytes: Vec<_> = input.queue.drain(..).collect();
                input.consumed += bytes.len() as u64;
                input.origins.clear();
                bytes.iter().any(|byte| !byte.is_ascii_whitespace()).then_some(input_id)
            };
            if let Some(input_id) = pending {
                session.broadcast_all(&ServerMessage::Said {
                    input_id: Some(input_id),
                    session_id: session.id.clone(),
                    text: "A queued message was not sent: the session ended. Start a new session with `resolute run` and send it again.".into(),
                    answer_is_secret: false,
                    kind: Some("input_not_sent".into()),
                });
            }
        }
        processes.release_owned_processes();
        session.broadcast_all(&ServerMessage::Closed {
            session_id: session.id.clone(),
            state: final_state.as_str().to_string(),
            reason: if let Some(why) = unanswered {
                why
            } else if session.killed.load(Ordering::SeqCst) {
                "session killed".to_string()
            } else {
                match ended {
                    crate::cli::agent::Ended::Deliberately => "session ended".to_string(),
                    crate::cli::agent::Ended::Left => "session detached".to_string(),
                    crate::cli::agent::Ended::SwitchTo { agent } => {
                        format!("{SWITCHING_TO_AGENT}`{agent}`")
                    }
                    crate::cli::agent::Ended::ScreenError(what) => what.to_string(),
                    crate::cli::agent::Ended::Unconfigured => NO_MODEL_CONFIGURED.to_string(),
                }
            },
        });
        match final_state.is_terminal() {
            true => self.broker.cancel(&session.id, "the session ended"),
            false => self.broker.withdraw_every_question(&session.id, "the session was detached"),
        }
        session.settle();
        if final_state == crate::session::state::State::Detached {
            let layout = crate::storage::Layout::at(&self.home);
            let row = self.status(&session.id).unwrap_or_else(|_| session.row());
            match keep_detached_status(&layout, &session.id, row) {
                Ok(()) => {
                    let mut held = self.inner.sessions.lock().unwrap_or_else(|e| e.into_inner());
                    if held.get(&session.id).is_some_and(|current| Arc::ptr_eq(current, &session)) { held.remove(&session.id); }
                }
                Err(why) => super::log::fault(&layout, &format!("Session {} remains in memory because its detached status could not be kept: {why}", session.id)),
            }
        }
        self.sessions_changed();
    }

    fn absent_session(&self, id: &str) -> Absent {
        let layout = crate::storage::Layout::at(&self.home);
        if let Some(why) = crate::session::Meta::written_by_a_newer_binary(&layout, id) {
            return Absent::WrittenByANewerBinary { why };
        }
        match crate::session::Meta::read_logged(&layout, id).map(|meta| meta.state) {
            Some(state) if state.is_terminal() => Absent::Terminal {
                state: state.as_str().to_string(),
            },
            _ => match crate::storage::presence::at(&layout.session_meta(id)) {
                crate::storage::presence::Presence::Unexaminable(err) => Absent::Unexaminable {
                    err: err.to_string(),
                },
                _ => Absent::Unknown,
            },
        }
    }

    pub fn attach(
        &self,
        id: &str,
        view: View,
        sink: Arc<dyn Sink>,
        cols: u16,
        rows: u16,
    ) -> Result<Role, String> {
        self.attach_as(
            id,
            self.next_client_id(),
            view,
            sink,
            cols,
            rows,
            Remedy::Command,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn pick_up_from_disk(
        &self,
        id: &str,
        client_id: u64,
        view: View,
        sink: Arc<dyn Sink>,
        cols: u16,
        rows: u16,
        remedy: Remedy,
    ) -> Result<Role, String> {
        let layout = crate::storage::Layout::at(&self.home);
        let Some(meta) = crate::session::Meta::read_logged(&layout, id) else {
            return Err(self.absent_session(id).told_to(id, remedy));
        };
        if meta.state.is_terminal() {
            return Err(self.absent_session(id).told_to(id, remedy));
        }
        self.start_or_resume(
            &meta.project_path,
            Some(id),
            Some(client_id),
            Some((view, sink, cols, rows)),
            None,
            None,
        )?;
        self.inner
            .detached
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|held| held != id);
        Ok(if self.interactive_client_id(id) == Some(client_id) { Role::Interactive } else { Role::ReadOnly })
    }

    fn claim_session_pickup(&self, id: &str) -> Arc<Mutex<()>> {
        let mut held = self.inner.picking_up.lock().unwrap_or_else(|e| e.into_inner());
        held.retain(|_, claim| claim.strong_count() > 0);
        if let Some(claim) = held.get(id).and_then(std::sync::Weak::upgrade) { return claim; }
        let claim = Arc::new(Mutex::new(()));
        held.insert(id.to_string(), Arc::downgrade(&claim));
        claim
    }

    pub fn resume_asked(
        &self,
        id: &str,
        model: Option<&str>,
        first_client: Option<(View, Arc<dyn Sink>, u16, u16)>,
        asked: &crate::daemon::protocol::Asked,
    ) -> Result<String, String> {
        self.resume_asked_with(id, model, first_client, asked, None)?.for_client()
    }

    pub(crate) fn hand_a_chat_message(&self, id: &str, said: &str, via: Option<crate::agents::connector::Platform>) -> ChatHanded {
        let Some(session) = self.get(id).filter(|session| !session.finished.load(Ordering::SeqCst)) else { return ChatHanded::NotHere; };
        if self.inner.agent_workers.lock().unwrap_or_else(|e| e.into_inner()).contains(id) { return ChatHanded::DrivenByAWake; }
        if session.headless_parent.is_some() {
            return ChatHanded::Refused(crate::agents::chat_words::a_headless_child_takes_no_messages(id));
        }
        match session.state() {
            crate::session::state::State::Detached => ChatHanded::NotHere,
            state if state.is_terminal() => ChatHanded::NotHere,
            crate::session::state::State::WaitingPlanApproval => ChatHanded::Refused(format!(
                "session {id} is waiting for its plan to be reviewed, so this message was not sent to it; the operator can rule on the plan in the dashboard with `/plan approve` or `/plan reject <reason>`, then send the message again"
            )),
            _ => ChatHanded::Queued(session.hear_a_chat(said, via)),
        }
    }

    pub(crate) fn the_chat(&self, id: &str, ticket: u64) -> ChatNow {
        let Some(session) = self.get(id).filter(|session| !session.finished.load(Ordering::SeqCst)) else { return ChatNow::Gone; };
        let taken_now = || session.chats_taken.lock().unwrap_or_else(|e| e.into_inner()).get(&ticket).cloned();
        let taken = match taken_now() {
            Some(taken) => Some(taken),
            None if session.chats_waiting.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(held, _, _)| *held == ticket) => return ChatNow::Waiting,
            None => taken_now(),
        };
        match taken {
            Some(ChatTaken { refused: Some(why), .. }) => ChatNow::Refused(why),
            Some(taken) if session.prompt_entries.load(Ordering::SeqCst) > taken.at_the_prompt_entry
                && session.at_the_prompt.load(Ordering::SeqCst)
                && !session.asking.load(Ordering::SeqCst) => ChatNow::BackAtThePrompt,
            Some(_) => ChatNow::Running,
            None => ChatNow::Gone,
        }
    }

    pub(crate) fn withdraw_if_waiting(&self, id: &str, ticket: u64) -> bool {
        let Some(session) = self.get(id) else { return true };
        let mut waiting = session.chats_waiting.lock().unwrap_or_else(|e| e.into_inner());
        let held = waiting.len();
        waiting.retain(|(queued, _, _)| *queued != ticket);
        waiting.len() < held
    }

    pub(crate) fn forget_the_chat(&self, id: &str, ticket: u64) {
        if let Some(session) = self.get(id) {
            session.chats_waiting.lock().unwrap_or_else(|e| e.into_inner()).retain(|(held, _, _)| *held != ticket);
            session.chats_taken.lock().unwrap_or_else(|e| e.into_inner()).remove(&ticket);
        }
    }

    pub(crate) fn hear_a_canary(&self, id: &str, said: &str) -> CanaryHeard {
        if let Some(session) = self.get(id) {
            if session.state().is_terminal() {
                return CanaryHeard::Ended;
            }
            session.hear_a_canary();
            return CanaryHeard::Woken;
        }
        let layout = crate::storage::Layout::at(&self.home);
        let meta = crate::session::Meta::read(&layout, id);
        let a_child = meta.as_ref().is_some_and(|meta| meta.parent_session.is_some());
        match meta.map(|meta| meta.state) {
            Some(state) if state.is_terminal() => CanaryHeard::Ended,
            Some(crate::session::state::State::Detached) if !a_child && !crate::session::live::open_in_this_process(id) => {
                let task = FirstTask { text: said.to_string(), from_the_operator: false };
                match self.resume_asked_with(id, None, None, &crate::daemon::protocol::Asked::default(), Some(task)).and_then(ResumePickup::for_client) {
                    Ok(_) => CanaryHeard::Resumed,
                    Err(why) => CanaryHeard::NotResumed(why),
                }
            }
            Some(crate::session::state::State::Detached) if a_child => CanaryHeard::NotResumed(
                format!("Session {id} is a detached child with no running worker. Its driving session must start its work again; this notification goes to the operator.")),
            Some(_) => CanaryHeard::Running,
            None => CanaryHeard::Ended,
        }
    }

    fn resume_asked_with(
        &self,
        id: &str,
        model: Option<&str>,
        first_client: Option<(View, Arc<dyn Sink>, u16, u16)>,
        asked: &crate::daemon::protocol::Asked,
        first_task: Option<FirstTask>,
    ) -> Result<ResumePickup, String> {
        let claim = self.claim_session_pickup(id);
        let _one_at_a_time = claim.lock().unwrap_or_else(|e| e.into_inner());
        if !crate::session::live::is_id(id) {
            return Err(format!(
                "`{id}` is not a session id, so there is nothing to resume. `resolute sessions` \
                 lists the ones there are."
            ));
        }
        let project_path = match self.get(id) {
            Some(session) => {
                let (state, finished) = {
                    let held = session.state.lock().unwrap_or_else(|e| e.into_inner());
                    (*held, session.finished.load(Ordering::SeqCst))
                };
                if !finished {
                    if state.is_terminal() {
                        return Err(Absent::Terminal { state: state.as_str().to_string() }.told_to(id, Remedy::Command));
                    }
                    return Ok(ResumePickup::AlreadyRunning(format!(
                        "Session {id} is already running in this daemon, so it was not resumed \
                         again and nothing was sent to it. `resolute attach {id}` joins it."
                    )));
                }
                let layout = crate::storage::Layout::at(&self.home);
                match crate::session::Meta::read_logged(&layout, id) {
                    Some(meta) if !meta.state.is_terminal() => meta.project_path,
                    _ => return Err(self.absent_session(id).told_to(id, Remedy::Command)),
                }
            }
            None => {
                let layout = crate::storage::Layout::at(&self.home);
                match crate::session::Meta::read_logged(&layout, id) {
                    Some(meta) if !meta.state.is_terminal() => meta.project_path,
                    _ => return Err(self.absent_session(id).told_to(id, Remedy::Command)),
                }
            }
        };
        let resumed = self.start_or_resume_asked(&project_path, Some(id), None, first_client, first_task, model, asked)?;
        self.inner
            .detached
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|held| held != id);
        Ok(ResumePickup::Resumed(resumed))
    }

    pub fn attach_as(
        &self,
        id: &str,
        client_id: u64,
        view: View,
        sink: Arc<dyn Sink>,
        cols: u16,
        rows: u16,
        remedy: Remedy,
    ) -> Result<Role, String> {
        self.attach_claimed(id, client_id, view, sink, cols, rows, remedy, PickUp::Allowed)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn watch_as(
        &self,
        id: &str,
        client_id: u64,
        view: View,
        sink: Arc<dyn Sink>,
        cols: u16,
        rows: u16,
        remedy: Remedy,
    ) -> Result<Role, String> {
        self.attach_claimed(id, client_id, view, sink, cols, rows, remedy, PickUp::Refused)
    }

    #[allow(clippy::too_many_arguments)]
    fn attach_claimed(
        &self,
        id: &str,
        client_id: u64,
        view: View,
        sink: Arc<dyn Sink>,
        cols: u16,
        rows: u16,
        remedy: Remedy,
        pick_up: PickUp,
    ) -> Result<Role, String> {
        let claim = self.claim_session_pickup(id);
        let _one_at_a_time = claim.lock().unwrap_or_else(|e| e.into_inner());
        if pick_up == PickUp::Refused && !self.is_running_here(id) {
            return Err(a_watcher_cannot_pick_up(id));
        }
        let Some(session) = self.get(id) else {
            return self.pick_up_from_disk(id, client_id, view, sink, cols, rows, remedy);
        };
        let _winding_down = session.teardown.lock().unwrap_or_else(|e| e.into_inner());
        let mut admitted = session.state.lock().unwrap_or_else(|e| e.into_inner());
        let state = *admitted;
        if session.finished.load(Ordering::SeqCst) {
            drop(admitted);
            let layout = crate::storage::Layout::at(&self.home);
            let project_path = match crate::session::Meta::read_logged(&layout, id) {
                Some(meta) if !meta.state.is_terminal() => meta.project_path,
                _ => return Err(self.absent_session(id).told_to(id, remedy)),
            };
            self.start_or_resume(
                &project_path,
                Some(id),
                Some(client_id),
                Some((view, sink, cols, rows)),
                None,
                None,
            )?;
            self.inner
                .detached
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|held| held != id);
            return Ok(if self.interactive_client_id(id) == Some(client_id) { Role::Interactive } else { Role::ReadOnly });
        }

        if state.is_terminal() {
            return Err(Absent::Terminal {
                state: state.as_str().to_string(),
            }
            .told_to(id, remedy));
        }
        let mut clients = session.clients.lock().unwrap_or_else(|e| e.into_inner());
        let saw_it_live = clients.iter().any(|client| client.id == client_id && client.view == View::Rendered);
        clients.retain(|client| client.id != client_id);
        if session.headless_parent.is_some() && view == View::Rendered {
            return Err(format!("Session {id} is a headless child and has no interactive terminal. Watch its events in the dashboard or inspect its log; attaching cannot start another worker."));
        }
        let role = Role::ReadOnly;
        let client = Arc::new(Client {
            id: client_id,
            view,
            role: Mutex::new(role),
            told_it_cannot_type: AtomicBool::new(false), control_taken: AtomicBool::new(false),
            permissions_replayed: Mutex::new(Default::default()),
            sink,
        });
        clients.push(Arc::clone(&client));
        self.offer_session_control(&session, &clients, state, Some(client_id));
        let role = client.role();
        client.send(&ServerMessage::Attached {
            session_id: id.to_string(),
            role,
            state: state.as_str().to_string(),
        });
        if client.view == View::Rendered && !saw_it_live {
            let history = if client.sink.tty().is_interactive() { &session.scrollback } else { &session.plain_scrollback };
            let mut scrollback: Vec<u8> = history
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .replay_output(id);
            if !client.sink.tty().is_interactive() && let Ok(text) = std::str::from_utf8(&scrollback) {
                scrollback = crate::cli::ui::palette::strip_ansi(text).into_bytes();
            }
            if !scrollback.is_empty() {
                client.send(&ServerMessage::Output {
                    session_id: id.to_string(),
                    bytes: scrollback,
                });
            }
        }
        if client.view == View::Rendered && !saw_it_live && client.sink.tty().is_interactive() {
            let bytes = session.terminal_preamble.lock().unwrap_or_else(|error| error.into_inner()).clone();
            if !bytes.is_empty() {
                client.send(&ServerMessage::TerminalPreamble { session_id: id.to_string(), bytes });
            }
        }
        self.replay_session_questions(id, &client);
        if role == Role::ReadOnly
            && client.view == View::Rendered
            && client.device().is_none()
            && control_level(client.sink.as_ref(), &self.home) >= super::levels::Level::Write
            && clients.iter().any(|held| held.role() == Role::Interactive && in_control_kind(held) == "browser")
        {
            client.control_taken.store(true, Ordering::SeqCst);
            client.told_it_cannot_type.store(true, Ordering::SeqCst);
            client.send(&ServerMessage::SessionNotice { session_id: id.to_string(), message: "The dashboard is in control of this session. Press Enter here to take control.".to_string() });
        }
        drop(clients);

        let worked_to = *session.worked_to.lock().unwrap_or_else(|e| e.into_inner());
        if state == crate::session::state::State::Detached
            && let Some(real) = worked_to.filter(|real| *real != crate::session::state::State::Detached && !real.is_terminal())
        {
            *admitted = real;
            *session.state_since.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
            session.broadcast_all(&ServerMessage::State {
                session_id: session.id.clone(),
                state: real.as_str().to_string(),
            });
        }
        drop(admitted);
        self.tell_a_terminal_what_waits(id, &client);

        if role == Role::Interactive && view == View::Rendered {
            *session.size.lock().unwrap_or_else(|e| e.into_inner()) = (cols, rows);
        }
        Ok(role)
    }

    fn offer_session_control(&self, session: &Session, clients: &[Arc<Client>], state: crate::session::state::State, newly_attached: Option<u64>) {
        for client in session.offer_control(&self.home, clients, state, newly_attached) {
            self.replay_session_questions(&session.id, &client);
        }
    }

    pub fn waiting_for_someone(&self, device: Option<&str>) -> Vec<Waiting> {
        let mut sessions: Vec<Arc<Session>> = self.inner.sessions.lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
        sessions.sort_by(|one, other| one.id.cmp(&other.id));
        let mut waiting = Vec::new();
        for session in sessions {
            let holding = session.headless_parent.as_deref().and_then(|parent| self.get(parent)).unwrap_or_else(|| Arc::clone(&session));
            let answerers: Vec<Option<super::levels::Level>> = holding
                .clients
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .filter(|client| client.asks_a_person())
                .map(|client| client.sink.remote_level(&self.home))
                .collect();
            for pending in self.broker.outstanding(&session.id) {
                let approving = super::levels::level_in_context(
                    &super::protocol::ClientMessage::PermDecide { session_id: session.id.clone(), call_id: pending.call_id.clone(), answer: Answer::Once, typed: None, reason: None },
                    &self.home,
                    &self.broker,
                );
                if answerers.iter().any(|level| level.is_none_or(|level| level >= approving)) {
                    continue;
                }
                let asked = self.inner.asked_of.lock().unwrap_or_else(|e| e.into_inner()).get(&(session.id.clone(), pending.call_id.clone())).cloned();
                if device.is_some_and(|device| asked.is_some_and(|asked| !asked.shows_to(device))) {
                    continue;
                }
                waiting.push(Waiting::Permission(pending));
            }
        }
        waiting.extend(super::canaries::waiting_for_the_owner(&crate::storage::Layout::at(&self.home)).into_iter().map(Waiting::Canary));
        waiting
    }

    fn tell_a_terminal_what_waits(&self, id: &str, client: &Client) {
        if client.view != View::Rendered || !client.asks_a_person() {
            return;
        }
        for waiting in self.waiting_for_someone(client.device().as_deref()) {
            client.send(&ServerMessage::Output {
                session_id: id.to_string(),
                bytes: waiting.told_in_a_terminal().into_bytes(),
            });
        }
    }

    fn replay_session_questions(&self, id: &str, client: &Client) {
        for pending in self.broker.outstanding(id) {
            let asked = self.inner.asked_of.lock().unwrap_or_else(|e| e.into_inner()).get(&(id.to_string(), pending.call_id.clone())).cloned();
            if client.device().is_some_and(|device| asked.is_some_and(|asked| !asked.shows_to(&device))) && !client.a_page_that_can_be_asked(&self.home) {
                continue;
            }
            client.replay_permission(&pending);
        }
    }

    pub fn interactive_client_id(&self, id: &str) -> Option<u64> {
        let session = self.get(id)?;
        let labeled_guard = session.state.lock().unwrap_or_else(|error| error.into_inner());
        let labeled = *labeled_guard;
        let clients = session.clients.lock().unwrap_or_else(|e| e.into_inner());
        self.offer_session_control(&session, &clients, labeled, None);
        clients
            .iter()
            .find(|c| c.role() == Role::Interactive)
            .map(|c| c.id)
    }

    pub fn detach_client(&self, id: &str, client_id: u64, reason: &str) -> bool {
        let Some(session) = self.get(id) else {
            return false;
        };
        let labeled_guard = session.state.lock().unwrap_or_else(|error| error.into_inner());
        let labeled = *labeled_guard;
        let drivable = !labeled.is_terminal() && !session.finished.load(Ordering::SeqCst);
        let mut clients = session.clients.lock().unwrap_or_else(|e| e.into_inner());
        let removed = clients.iter().find(|c| c.id == client_id).cloned();
        clients.retain(|c| c.id != client_id);
        if drivable { self.offer_session_control(&session, &clients, labeled, None); }
        let empty = clients.is_empty();
        drop(clients);
        drop(labeled_guard);

        if let Some(client) = &removed {
            client.send(&ServerMessage::Closed {
                session_id: id.to_string(),
                state: labeled.as_str().to_string(),
                reason: reason.to_string(),
            });
        }

        if empty && session.headless_parent.is_none() && !session.finished.load(Ordering::SeqCst) {
            session.ready.notify_all();
        }
        removed.is_some()
    }

    pub fn starting_terminal(&self, id: &str, client_id: u64) {
        if let Some(session) = self.get(id) {
            session.starting_client.store(client_id, Ordering::SeqCst);
        }
    }

    pub fn keys(&self, id: &str, client_id: u64, bytes: &[u8]) -> Result<(), String> {
        self.keys_relayed(id, client_id, bytes, false)
    }

    pub fn keys_relayed(&self, id: &str, client_id: u64, bytes: &[u8], typed: bool) -> Result<(), String> {
        self.require_input_open(id)?;
        let session = self
            .get(id)
            .ok_or_else(|| self.absent_live_session(id))?;
        let labeled_guard = session.state.lock().unwrap_or_else(|error| error.into_inner());
        let labeled = *labeled_guard;
        let (interactive, watching, attached, takes_control_back) = {
            let clients = session.clients.lock().unwrap_or_else(|e| e.into_inner());
            self.offer_session_control(&session, &clients, labeled, None);
            let takes_control_back = an_enter_key(bytes)
                && clients.iter().any(|c| c.id == client_id && c.role() != Role::Interactive && c.control_taken.load(Ordering::SeqCst));
            if let Some(reader) = clients.iter().find(|c| c.id == client_id && c.role() != Role::Interactive)
                && !takes_control_back
                && bytes != INTERRUPT
                && !reader.told_it_cannot_type.swap(true, Ordering::SeqCst)
            {
                reader.send(&ServerMessage::SessionNotice {
                    session_id: id.to_string(),
                    message: format!(
                        "This terminal only watches session {id}: what you type here is not sent. {}", why_control_is_not_here(id, client_id, &clients, &self.home)
                    ),
                });
            }
            (
                clients
                    .iter()
                    .any(|c| c.id == client_id && c.role() == Role::Interactive),
                clients
                    .iter()
                    .filter(|c| c.id != client_id && c.view == View::Rendered)
                    .count(),
                clients.iter().any(|c| c.id == client_id),
                takes_control_back,
            )
        };
        drop(labeled_guard);
        if takes_control_back {
            return self.take_control(id, client_id);
        }
        if bytes == INTERRUPT && attached && !interactive {
            let running = !matches!(session.state(), crate::session::state::State::WaitingUserInput | crate::session::state::State::Queued);
            if running && session.starting_client.load(Ordering::SeqCst) == client_id && self.take_control(id, client_id).is_ok() {
                if session.starting_client.compare_exchange(client_id, NO_FIRST_CLIENT, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
                    session.stopped_by.store(client_id, Ordering::SeqCst);
                    self.stop_the_running_turn(&session, "Ctrl-C in its starting terminal took control back and stopped the running turn", "Ctrl-C took control back to this terminal and stopped this turn. A second Ctrl-C disconnects this terminal; the session remains in the daemon.", None);
                }
                return Ok(());
            }
            self.detach_client(id, client_id, "Ctrl-C disconnected this watching terminal; the session goes on as it was.");
            return Ok(());
        }
        if !interactive {
            return Ok(());
        }
        let running = !matches!(
            session.state(),
            crate::session::state::State::WaitingUserInput | crate::session::state::State::Queued
        );
        if bytes == INTERRUPT && running && session.starting_client.compare_exchange(client_id, NO_FIRST_CLIENT, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
            session.stopped_by.store(client_id, Ordering::SeqCst);
            self.stop_the_running_turn(&session, "Ctrl-C stopped the running turn in its starting terminal", "Ctrl-C stopped this turn. A second Ctrl-C disconnects this terminal; the session remains in the daemon.", None);
            return Ok(());
        }
        if bytes == INTERRUPT {
            let let_go = match session.state() {
                crate::session::state::State::Queued => format!(
                    "Ctrl-C disconnected this terminal; the session keeps its place in the queue and \
                     starts when a place frees. `resolute attach {id}` rejoins it, and `resolute kill {id}` withdraws it."
                ),
                _ => format!(
                    "Ctrl-C disconnected this terminal; the session keeps running in the daemon. \
                     `resolute attach {id}` rejoins it, and `resolute kill {id}` stops it."
                ),
            };
            self.detach_client(id, client_id, if watching > 0 { HANDED_OVER } else { &let_go });
            return Ok(());
        }
        let principal = session.clients.lock().unwrap_or_else(|error| error.into_inner()).iter().find(|client| client.id == client_id).map(|client| Arc::clone(&client.sink));
        let _entry = self.admit_request(Some(HeldRequest::Keys { session: id.to_string(), bytes: bytes.to_vec(), typed, principal: principal.as_ref().map(|sink| HeldPrincipal::capture(sink.as_ref(), &self.home)) }))?;
        session.push_live_input_from(bytes, principal.map(|sink| (self.home.clone(), sink)), typed)
    }

    fn stop_the_running_turn(&self, session: &Session, withdrawn_because: &str, said: &str, already_answered: Option<u64>) {
        session.ctrl_c_stops_this_turn(true);
        self.broker.withdraw_every_question(&session.id, withdrawn_because);
        crate::sandbox::kill::kill_tree(&session.id);
        if session.asking.load(Ordering::SeqCst) { session.push_input(INTERRUPT); }
        let notice = ServerMessage::SessionNotice { session_id: session.id.clone(), message: said.to_string() };
        for client in session.clients.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|client| Some(client.id) != already_answered) {
            client.send(&notice);
        }
    }

    pub fn stop_the_turn(&self, id: &str, client_id: u64) -> Result<(), String> {
        self.require_input_open(id)?;
        let session = self.get(id).ok_or_else(|| self.absent_live_session(id))?;
        let stopper = {
            let labeled_guard = session.state.lock().unwrap_or_else(|error| error.into_inner());
            let labeled = *labeled_guard;
            let clients = session.clients.lock().unwrap_or_else(|e| e.into_inner());
            self.offer_session_control(&session, &clients, labeled, None);
            match clients.iter().find(|client| client.id == client_id) {
                None => return Err(format!("This client is not watching session {id}, so it cannot stop its turn.")),
                Some(client) if client.role() != Role::Interactive => return Err(format!("Another client is in control of session {id}, so this one cannot stop its turn.")),
                Some(client) => who_took_it(client),
            }
        };
        if !matches!(session.state(), crate::session::state::State::Running | crate::session::state::State::WaitingPermission) {
            return Err(format!("Session {id} is not working on a turn, so there is nothing to stop."));
        }
        self.stop_the_running_turn(&session, &format!("{stopper} stopped the running turn"), &format!("{stopper} stopped this turn. The session goes on to the next message."), Some(client_id));
        Ok(())
    }

    pub fn take_control(&self, id: &str, client_id: u64) -> Result<(), String> {
        self.require_input_open(id)?;
        let session = self.get(id).ok_or_else(|| self.absent_live_session(id))?;
        if session.headless_parent.is_some() {
            return Err(format!("Session {id} is a headless child, so no client can take control of it."));
        }
        let labeled_guard = session.state.lock().unwrap_or_else(|error| error.into_inner());
        let labeled = *labeled_guard;
        let clients = session.clients.lock().unwrap_or_else(|e| e.into_inner());
        let Some(taker) = clients.iter().find(|client| client.id == client_id).cloned() else {
            return Err(format!("This client is not watching session {id}, so it cannot take control of it."));
        };
        if control_level(taker.sink.as_ref(), &self.home) < super::levels::Level::Write {
            return Err(format!("This client can only watch session {id}."));
        }
        if taker.role() == Role::Interactive {
            return Ok(());
        }
        let taken_by = who_took_it(&taker);
        for held in clients.iter().filter(|client| client.id != client_id && client.role() == Role::Interactive) {
            *held.role.lock().unwrap_or_else(|error| error.into_inner()) = Role::ReadOnly;
            held.control_taken.store(true, Ordering::SeqCst);
            held.told_it_cannot_type.store(true, Ordering::SeqCst);
            held.send(&ServerMessage::Attached { session_id: id.to_string(), role: Role::ReadOnly, state: labeled.as_str().to_string() });
            held.send(&ServerMessage::SessionNotice {
                session_id: id.to_string(),
                message: match held.view {
                    View::Rendered => format!("{taken_by} took control of this session. Press Enter here to take it back."),
                    View::Events => format!("{taken_by} took control of this session."),
                },
            });
        }
        *taker.role.lock().unwrap_or_else(|error| error.into_inner()) = Role::Interactive;
        taker.control_taken.store(false, Ordering::SeqCst);
        taker.told_it_cannot_type.store(false, Ordering::SeqCst);
        taker.send(&ServerMessage::Attached { session_id: id.to_string(), role: Role::Interactive, state: labeled.as_str().to_string() });
        self.replay_session_questions(id, &taker);
        Ok(())
    }

    fn absent_live_session(&self, id: &str) -> String {
        let layout = crate::storage::Layout::at(&self.home);
        if crate::session::Meta::read(&layout, id).is_some_and(|meta| meta.state.is_terminal()) {
            return format!("Session {id} has ended. Start a new session with `resolute run`.");
        }
        if crate::session::Meta::read(&layout, id).is_some_and(|meta| meta.state == crate::session::state::State::Detached) {
            format!("Session {id} is detached; `resolute attach {id}` picks it up before a live action.")
        } else { format!("Session {id} is not running in this daemon.") }
    }

    pub(crate) fn input_received(&self, id: &str) -> Option<u64> {
        self.get(id).map(|session| session.input.lock().unwrap_or_else(|e| e.into_inner()).received)
    }

    pub(crate) fn ended_state_of(&self, id: &str) -> Option<crate::session::state::State> {
        if let Some(session) = self.get(id) {
            return Some(session.state()).filter(|state| state.is_terminal());
        }
        crate::session::Meta::read(&crate::storage::Layout::at(&self.home), id).map(|meta| meta.state).filter(|state| state.is_terminal())
    }

    pub fn require_live(&self, id: &str) -> Result<(), String> {
        self.get(id)
            .map(|_| ())
            .ok_or_else(|| self.absent_live_session(id))
    }

    pub(crate) fn require_input_open(&self, id: &str) -> Result<(), String> {
        let session = self.get(id).ok_or_else(|| self.absent_live_session(id))?;
        if session.state().is_terminal() { return Err(format!("Session {id} has ended. Start a new session with `resolute run`.")); }
        Ok(())
    }

    pub fn input(&self, id: &str, client_id: u64, text: &str) -> Result<(), String> {
        self.input_identified(id, client_id, text, None)
    }

    pub fn input_identified(&self, id: &str, client_id: u64, text: &str, input_id: Option<&str>) -> Result<(), String> {
        self.require_input_open(id)?;
        let session = self
            .get(id)
            .ok_or_else(|| self.absent_live_session(id))?;
        if session.headless_parent.is_some() { return Err(format!("Session {id} is a headless child and accepts no interactive input.")); }
        let labeled_guard = session.state.lock().unwrap_or_else(|error| error.into_inner());
        let labeled = *labeled_guard;
        let principal = {
            let clients = session.clients.lock().unwrap_or_else(|error| error.into_inner());
            self.offer_session_control(&session, &clients, labeled, None);
            match clients.iter().find(|client| client.id == client_id && client.role() == Role::Interactive) {
                Some(client) => Some(Arc::clone(&client.sink)),
                None => return Err(why_control_is_not_here(id, client_id, &clients, &self.home)),
            }
        };
        drop(labeled_guard);
        self.input_composed_identified(id, text, principal, input_id)
    }

    pub(crate) fn require_control(&self, id: &str, client_id: u64) -> Result<(), String> {
        self.require_input_open(id)?;
        let session = self.get(id).ok_or_else(|| self.absent_live_session(id))?;
        let labeled_guard = session.state.lock().unwrap_or_else(|error| error.into_inner());
        let labeled = *labeled_guard;
        let clients = session.clients.lock().unwrap_or_else(|error| error.into_inner());
        self.offer_session_control(&session, &clients, labeled, None);
        match clients.iter().any(|client| client.id == client_id && client.role() == Role::Interactive) {
            true => Ok(()),
            false => Err(why_control_is_not_here(id, client_id, &clients, &self.home)),
        }
    }

    pub fn terminal_size(&self, id: &str) -> Option<(u16, u16)> {
        self.get(id).map(|session| *session.size.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn answer_the_open_question(&self, id: &str, client_id: u64, text: &str, secret: bool, question: Option<u64>) -> Result<(), Unanswered> {
        let session = self.get(id).ok_or_else(|| Unanswered::Refused(format!("Session {id} is not running in this daemon.")))?;
        if session.headless_parent.is_some() {
            return Err(Unanswered::Refused(format!("Session {id} is a headless child and accepts no interactive input.")));
        }
        let labeled_guard = session.state.lock().unwrap_or_else(|error| error.into_inner());
        let labeled = *labeled_guard;
        let principal = {
            let clients = session.clients.lock().unwrap_or_else(|error| error.into_inner());
            self.offer_session_control(&session, &clients, labeled, None);
            match clients.iter().find(|client| client.id == client_id && client.role() == Role::Interactive) {
                Some(client) => Some(Arc::clone(&client.sink)),
                None => return Err(Unanswered::Refused(why_control_is_not_here(id, client_id, &clients, &self.home))),
            }
        };
        drop(labeled_guard);
        let mut input = session.input.lock().unwrap_or_else(|e| e.into_inner());
        if !session.asking.load(Ordering::SeqCst) {
            return Err(Unanswered::NotAsking);
        }
        if question.is_some_and(|named| named != session.question.load(Ordering::SeqCst)) {
            return Err(Unanswered::NotThisQuestion);
        }
        if secret && !session.answer_is_secret.load(Ordering::SeqCst) {
            return Err(Unanswered::NotForASecret);
        }
        let operator = principal.as_ref().map(|sink| sink.input_operator()).unwrap_or_else(crate::cli::operator_name);
        input.add_principal(principal.map(|sink| (self.home.clone(), sink)));
        let line = typed_line(text);
        if secret {
            input.secret_answer = Some(line.clone());
        }
        input.extend_from(&line, operator);
        session.ready.notify_all();
        Ok(())
    }

    pub(crate) fn input_the_daemon_composed_by(&self, id: &str, text: &str, operator: &str) -> Result<(), String> {
        struct ComposedBy(String);
        impl Sink for ComposedBy {
            fn send(&self, _: &ServerMessage) {}
            fn device(&self) -> Option<String> { None }
            fn asks_a_person(&self) -> bool { false }
            fn input_operator(&self) -> String { self.0.clone() }
        }
        self.input_composed_from(id, text, Some(Arc::new(ComposedBy(operator.to_string()))))
    }

    pub fn input_the_daemon_composed(&self, id: &str, text: &str) -> Result<(), String> {
        self.input_composed_from(id, text, None)
    }

    pub(super) fn input_composed_from(&self, id: &str, text: &str, principal: Option<Arc<dyn Sink>>) -> Result<(), String> {
        self.input_composed_identified(id, text, principal, None)
    }

    fn input_composed_identified(&self, id: &str, text: &str, principal: Option<Arc<dyn Sink>>, input_id: Option<&str>) -> Result<(), String> {
        let _entry = self.admit_request(Some(HeldRequest::Input {
            session: id.to_string(), text: text.to_string(), input_id: input_id.map(str::to_string), principal: principal.as_ref().map(|sink| HeldPrincipal::capture(sink.as_ref(), &self.home)),
        }))?;
        self.require_input_open(id)?;
        let session = self
            .get(id)
            .ok_or_else(|| self.absent_live_session(id))?;
        if session.headless_parent.is_some() { return Err(format!("Session {id} is a headless child and accepts no interactive input.")); }
        let layout = crate::storage::Layout::at(&self.home);
        let events = layout.session_events(id);
        let unread = |why: std::io::Error| format!("Composed input for session `{id}` was not queued because its session header at {} could not be read ({why}). Repair or restore the session log as a regular file this account can read, then retry the input.", events.display());
        let deadline = Instant::now() + Duration::from_secs(2);
        let first = loop {
            match crate::storage::atomic::open_regular_file(&events, false) {
                Ok(file) => {
                    let mut first = String::new();
                    match std::io::BufRead::read_line(&mut std::io::BufReader::new(file), &mut first) {
                        Ok(_) if first.ends_with('\n') => break first,
                        Ok(_) => {}
                        Err(why) if why.kind() == std::io::ErrorKind::NotFound => {}
                        Err(why) => return Err(unread(why)),
                    }
                }
                Err(why) if why.kind() == std::io::ErrorKind::NotFound => {}
                Err(why) => return Err(unread(why)),
            }
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return Err(format!("This input for session `{id}` was not queued because its session log at {} is not written yet. Try again in a moment.", events.display()));
            };
            std::thread::sleep(left.min(Duration::from_millis(20)));
        };
        let agent = serde_json::from_str::<Value>(&first).ok().and_then(|start| {
            start.get("payload")?.get("agent")?.as_str().map(str::to_string)
        });
        let _admission = agent.as_deref().map(|name| crate::agents::index::update_lock(&layout, name)).transpose()?;
        if let Some(name) = agent.as_deref()
            && !session.asking.load(Ordering::SeqCst) && crate::agents::index::state_of(&layout, name)? == crate::agents::lifecycle::State::Updating {
                return Err(format!("Agent `{name}` has an update held or running. This message was not queued. Retry after `resolute agent status {name}` says it landed."));
            }
        if turns_rebel_off(text) && principal.as_ref().and_then(|sink| sink.remote_level(&self.home)).is_none_or(|level| level >= super::levels::Level::Write) {
            let operator = principal.as_ref().map(|sink| sink.input_operator()).unwrap_or_else(crate::cli::operator_name);
            self.withdraw_rebel_with_its_descendants(id, &session, &operator, None);
        }
        session.push_identified_input_from(&typed_line(text), principal.map(|sink| (self.home.clone(), sink)), input_id)
    }

    pub fn turn_rebel_on(&self, id: &str, typed: &str, operator: &str) -> Result<String, String> {
        self.require_input_open(id)?;
        if !crate::sandbox::rebel::type_back_accepted(typed) {
            return Err(crate::cli::agent::REBEL_NOT_ACTIVATED.to_string());
        }
        let session = self.get(id).ok_or_else(|| self.absent_live_session(id))?;
        if session.headless_parent.is_some() { return Err(format!("Session {id} is a headless child. Activate Rebel Mode from its driving session instead.")); }
        let (completed, answer) = std::sync::mpsc::channel();
        session.revocations.lock().unwrap_or_else(|e| e.into_inner()).push_back(crate::cli::ui::screen::Revocation {
            what: crate::cli::ui::screen::Revoked::RebelOn(completed), operator: operator.to_string(), completed: None,
        });
        session.ready.notify_all();
        answer.recv_timeout(REVOCATION_WAIT).map_err(|err| match err {
            std::sync::mpsc::RecvTimeoutError::Disconnected => format!("Session {id} ended before activating Rebel Mode. Start a new session with `resolute run`."),
            std::sync::mpsc::RecvTimeoutError::Timeout => format!("Session {id} has not applied Rebel Mode yet; it remains queued for its session thread. Inspect the session status before trying again."),
        })?
    }

    pub fn turn_rebel_off(&self, id: &str, operator: &str) -> Result<(), String> {
        self.require_input_open(id)?;
        let session = self.get(id).ok_or_else(|| self.absent_live_session(id))?;
        let (completed, answer) = std::sync::mpsc::channel();
        self.withdraw_rebel_with_its_descendants(id, &session, operator, Some(completed));
        answer.recv_timeout(REVOCATION_WAIT).map_err(|err| match err {
            std::sync::mpsc::RecvTimeoutError::Disconnected => format!("Session {id} ended before it turned Rebel Mode off, so no later call of that session runs on it."),
            std::sync::mpsc::RecvTimeoutError::Timeout => format!(
                "Session {id} has not turned Rebel Mode off yet. A session applies it before its next tool call, and this one has not reached a tool call in {}s: it is waiting on its model or on a tool already running. It stays queued, so its next tool call is checked with every permission layer back; the session log records the `mode_change` when it lands.",
                REVOCATION_WAIT.as_secs()
            ),
        })?
    }

    pub fn resize(&self, id: &str, cols: u16, rows: u16) {
        if let Some(session) = self.get(id)
            && session.headless_parent.is_none() {
                *session.size.lock().unwrap_or_else(|e| e.into_inner()) = (cols, rows);
            }
    }

    fn announce_to_parent_watchers(&self, session: &Session, message: &ServerMessage) {
        if let Some(parent) = session.headless_parent.as_deref().and_then(|id| self.get(id)) {
            for client in parent.clients.lock().unwrap_or_else(|e| e.into_inner()).iter() {
                if client.view == View::Events { client.send(message); }
            }
        }
    }

    pub fn decide(
        &self,
        id: &str,
        call_id: &str,
        answer: Answer,
        operator: &str,
        typed: Option<&str>,
        reason: Option<&str>,
    ) -> Result<(), String> {
        self.decide_verified(id, call_id, answer, operator, typed, reason, false)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn decide_verified(
        &self,
        id: &str,
        call_id: &str,
        answer: Answer,
        operator: &str,
        typed: Option<&str>,
        reason: Option<&str>,
        verified: bool,
    ) -> Result<(), String> {
        self.broker
            .decide_credentialed(id, call_id, answer, operator, typed, reason, verified)?;
        Ok(())
    }

    pub fn end(&self, id: &str) -> Result<crate::sandbox::kill::EndTiming, String> {
        let Some(session) = self.get(id) else {
            return Err(self.nothing_here_to_wind_down(id));
        };
        if session.headless_parent.is_some() {
            self.kill(id, false)?;
            return Ok(crate::sandbox::kill::EndTiming::Immediate);
        }
        if session.finished.load(Ordering::SeqCst) && !crate::session::live::open_in_this_process(id) {
            return Err(self.nothing_here_to_wind_down(id));
        }
        let still_waiting = {
            let _admission = self.inner.admission.lock().unwrap_or_else(|e| e.into_inner());
            session.ending.store(true, Ordering::SeqCst);
            self.inner.waiting_for_a_slot.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|held| held == id)
        };
        if still_waiting {
            self.kill(id, false)?;
            return Ok(crate::sandbox::kill::EndTiming::Withdrawn);
        }
        crate::tools::pending::cancel_owner(id);
        self.broker.cancel(id, "the session was ended");
        session.push_input(b"/end\r");
        Ok(crate::sandbox::kill::end_timing(session.state()))
    }

    pub fn revoke_grant(&self, id: &str, grant_id: &str, operator: &str) -> Result<(), String> {
        let session = self
            .get(id)
            .ok_or_else(|| self.absent_live_session(id))?;
        let (completed, answer) = std::sync::mpsc::channel();
        {
            let input = session.input.lock().unwrap_or_else(|e| e.into_inner());
            if input.closed || session.finished.load(Ordering::SeqCst) {
                return Err(format!("Session {id} is not accepting revocations. Inspect `resolute grants list {id}`."));
            }
            session.revocations.lock().unwrap_or_else(|e| e.into_inner()).push_back(crate::cli::ui::screen::Revocation {
                what: crate::cli::ui::screen::Revoked::Grant(grant_id.to_string()), operator: operator.to_string(), completed: Some(completed),
            });
            session.ready.notify_all();
        }
        answer.recv_timeout(REVOCATION_WAIT).map_err(|err| match err {
            std::sync::mpsc::RecvTimeoutError::Disconnected => format!(
                "Session {id} ended before it applied the revocation of grant {grant_id}, so no \
                 later call of that session can use the grant. `resolute grants show` shows the \
                 standing grants that remain."
            ),
            std::sync::mpsc::RecvTimeoutError::Timeout => format!(
            "Session {id} has not applied the revocation of grant {grant_id} yet. A session applies a revocation before its next tool call, and this one has not reached a tool call in {}s: it is waiting on its model or on a tool already running. The revocation stays queued, so its next tool call is asked about again rather than allowed by that grant; the session log records `grant_revoked` when it lands.",
            REVOCATION_WAIT.as_secs()
        ),
        })?
    }

    pub fn kill_saying(&self, id: &str, force: bool, reason: Option<&str>) -> Result<WhatTheKillDid, String> {
        self.kill_giving(id, force, reason.filter(|reason| !reason.trim().is_empty()))
    }

    pub fn kill(&self, id: &str, force: bool) -> Result<WhatTheKillDid, String> {
        self.kill_giving(id, force, None)
    }

    fn kill_giving(&self, id: &str, force: bool, reason: Option<&str>) -> Result<WhatTheKillDid, String> {
        crate::tools::pending::cancel_owner(id);
        let Some(session) = self.get(id) else {
            return self.abandon_where_it_lies(id, reason);
        };
        if let Some(reason) = reason {
            session.kill_reason.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(|| reason.to_string());
        }
        if session.finished.load(Ordering::SeqCst) && !crate::session::live::open_in_this_process(id) {
            let abandoned = self.abandon_where_it_lies(id, reason)?;
            session.stop_for_good();
            session.set_state(crate::session::state::State::Killed);
            self.inner.sessions.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
            return Ok(abandoned);
        }
        session.stop_for_good();
        session.set_state(crate::session::state::State::Killed);
        self.broker.cancel(id, "the session was killed");
        let children: Vec<String> = self.inner.sessions.lock().unwrap_or_else(|e| e.into_inner())
            .values().filter(|child| child.headless_parent.as_deref() == Some(id))
            .map(|child| child.id.clone()).collect();
        let mut child_failures = Vec::new();
        for child in children {
            let because = match reason {
                Some(reason) => format!("its parent session {id} was killed, with the reason: {reason}"),
                None => format!("its parent session {id} was killed"),
            };
            if let Err(why) = self.kill_giving(&child, force, Some(&because)) { child_failures.push(why); }
        }

        let forced = match force {
            true => {
                let killed = crate::sandbox::kill::kill_tree(id);
                if killed > 0 {
                    session.broadcast_output(
                        format!(
                            "{killed} tool process(es) were SIGKILLed without a grace period \
                             (`--force`): nothing was given the chance to flush.\r\n"
                        )
                        .as_bytes(),
                    );
                }
                0
            }
            false => crate::sandbox::kill::terminate_tree(id, crate::sandbox::kill::SIGKILL_GRACE),
        };
        if forced > 0 {
            session.broadcast_output(
                format!(
                    "{forced} tool process(es) did not exit on SIGTERM within {}s \
                     and were force-killed.\r\n",
                    crate::sandbox::kill::SIGKILL_GRACE.as_secs()
                )
                .as_bytes(),
            );
        }

        let layout = crate::storage::Layout::at(&self.home);
        let canaries = crate::tools::canary::state::all(&layout)
            .into_iter()
            .filter(|c| c.session == id && c.active())
            .count();
        if let Some(notice) = crate::sandbox::kill::canary_notice(canaries) {
            session.broadcast_output(format!("{notice}\r\n").as_bytes());
        }

        session.close_input();
        self.settled_after_a_kill(&session, id)?;
        if !child_failures.is_empty() { return Err(child_failures.join("; ")); }
        Ok(WhatTheKillDid::StoppedIt)
    }

    fn nothing_here_to_wind_down(&self, id: &str) -> String {
        let plain = format!("Session {id} is not running in this daemon.");
        let layout = crate::storage::Layout::at(&self.home);
        let open_on_disk = crate::session::Meta::read(&layout, id)
            .is_some_and(|meta| !meta.state.is_terminal());
        if !open_on_disk {
            return plain;
        }
        format!(
            "{plain} It is detached: open on disk, with nothing running it, so there is no \
             turn here to wind down. `resolute attach {id}` or `resolute resume {id}` takes \
             it up again in this daemon, and `resolute kill {id}` abandons it where it lies \
             without running any of it."
        )
    }

    pub fn stop_admitting_tools(&self) {
        self.inner.stopping.store(true, Ordering::SeqCst);
        crate::tools::pending::cancel_under(&self.home);
    }

    pub(crate) fn session_file_policy(&self) -> crate::storage::perms::Policy {
        crate::storage::perms::Policy::from_config(
            crate::config::load_for_cwd(&self.home)
                .ok()
                .as_ref()
                .and_then(|config| config.get("file_permissions"))
                .and_then(|entry| entry.node.as_str()),
        )
        .unwrap_or_default()
    }

    fn abandon_where_it_lies(&self, id: &str, reason: Option<&str>) -> Result<WhatTheKillDid, String> {
        let layout = crate::storage::Layout::at(&self.home);
        if let Err(error) = std::fs::metadata(layout.session(id))
            && error.kind() == std::io::ErrorKind::NotFound
        {
            return Err(format!(
                "No session `{id}` is on this machine, so there is nothing to kill. \
                 `resolute sessions --all` lists the ones there are."
            ));
        }
        let policy = self.session_file_policy();
        if let Some(pid) = crate::session::live::running_in_another_process(&layout, policy, id) {
            return Err(format!(
                "Session {id} is running in process {pid}, outside this daemon, so the daemon \
                 cannot stop it. Stop it where it runs: Ctrl-C in the terminal that started \
                 it, or `kill {pid}`. The next daemon start or `resolute resume {id}` \
                 records where it stopped."
            ));
        }
        if let Some(meta) = crate::session::Meta::read_logged(&layout, id)
            && meta.state.is_terminal() {
            crate::sandbox::kill::kill_tree(id);
            self.inner.detached.lock().unwrap_or_else(|e| e.into_inner()).retain(|held| held != id);
            self.sessions_changed();
            return Ok(WhatTheKillDid::AbandonedIt { was: meta.state });
        }
        let mut session =
            crate::session::live::LiveSession::resume(&layout, policy, 4096, id).map_err(|why| {
                format!("Session {id} is not running in this daemon, and it cannot be ended where it lies. {why}")
            })?;
        let was = session.state();
        if let Some(reason) = reason {
            session.killed_because(reason);
        }
        session
            .end(crate::session::state::State::Killed, crate::session::state::Reason::OperatorKill)
            .map_err(|err| {
                format!("Session {id} is not running in this daemon, and its log could not be closed: {err}")
            })?;
        crate::sandbox::kill::kill_tree(id);
        self.inner
            .detached
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|held| held != id);
        self.sessions_changed();
        Ok(WhatTheKillDid::AbandonedIt { was })
    }

    fn settled_after_a_kill(&self, session: &Arc<Session>, id: &str) -> Result<(), String> {
        self.settled_within(session, id, SETTLING_AFTER_A_KILL)
    }

    fn settled_within(
        &self,
        session: &Arc<Session>,
        id: &str,
        within: Duration,
    ) -> Result<(), String> {
        let deadline = Instant::now() + within;
        while Instant::now() < deadline {
            if session.finished.load(Ordering::SeqCst) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Err(format!(
            "Session {id} was told to stop and its tool processes were ended, and it \
             had not finished {within:?} later, so its log does not yet say it \
             ended. `resolute sessions` says what it holds now."
        ))
    }

    fn detached_row(&self, id: &str) -> Option<Value> {
        let layout = crate::storage::Layout::at(&self.home);
        let crate::cli::sessions_cmd::Scanned::Row(row) = super::sessionctl::scan_growing(&layout, id, &layout.session_events(id)) else { return None; };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |age| age.as_secs() as i64);
        let started = crate::events::clock::epoch_from_iso8601(&row.started).unwrap_or(now);
        let active = crate::events::clock::epoch_from_iso8601(&row.last_activity).unwrap_or(now);
        let mut saved = std::fs::read(layout.session(id).join("daemon_state.json")).ok().and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok()).unwrap_or_else(|| json!({}));
        let mut row = json!({
            "session_id":row.id, "state":row.state.as_str(), "state_said":row.state.as_it_stands(), "state_secs":now.saturating_sub(active).max(0),
            "model":row.model, "fell_back_to":row.fell_back_to,
            "model_said":crate::session::chosen::model_said(&row.model, row.fell_back_to.as_deref()),
            "project":row.project, "turns":row.turns, "age_sec":now.saturating_sub(started).max(0),
            "worker_running":false, "asking":false, "waiting_on_question":false, "clients":0,
            "modes":[], "held_by":null, "not_whole":row.not_whole,
        });
        if let (Some(object), Some(snapshot)) = (row.as_object_mut(), saved.as_object_mut()) {
            for (key, value) in std::mem::take(snapshot) {
                if !matches!(key.as_str(), "session_id" | "state" | "state_said" | "state_secs" | "project" | "age_sec" | "worker_running" | "clients" | "asking" | "waiting_on_question" | "model" | "fell_back_to" | "model_said" | "turns" | "not_whole") { object.insert(key, value); }
            }
        }
        clear_detached_status(&mut row);
        row["gates"] = gates_from_the_log(&layout, id);
        Some(row)
    }

    pub fn list(&self) -> Vec<Value> {
        let held: Vec<Arc<Session>> = self.inner.sessions.lock().unwrap_or_else(|error| error.into_inner()).values().cloned().collect();
        let mut rows: Vec<Value> = held.iter().map(|session| session.row()).collect();
        let detached = self.inner.detached.lock().unwrap_or_else(|error| error.into_inner()).clone();
        for id in detached {
            if !rows.iter().any(|row| row["session_id"] == id)
                && let Some(row) = self.detached_row(&id) { rows.push(row); }
        }
        rows.sort_by_key(|row| row["age_sec"].as_u64().unwrap_or(0));
        rows
    }

    #[cfg(test)]
    pub(crate) fn hold_as_detached(&self, id: &str) {
        self.inner.detached.lock().unwrap_or_else(|e| e.into_inner()).push(id.to_string());
    }

    pub fn state_and_last_turn(&self, id: &str) -> Option<(String, bool)> {
        let row = self.status(id).ok()?;
        Some((row["state"].as_str()?.to_string(), row["turn_failed"].as_bool()?))
    }

    pub fn hand_to_a_device(&self, id: &str, device: &str) -> Result<String, String> {
        let Some(session) = self.get(id) else {
            return Err(format!("Session {id} is not running in this daemon, so it cannot be handed over. `resolute attach {id}` takes it up again first."));
        };
        let book = super::devices::read_the_book(&self.home)?;
        let Some(row) = book.paired.iter().find(|row| row.id == device) else {
            return Err(format!("No paired device has the id `{device}`. `resolute devices` lists them."));
        };
        *session.held_by.lock().unwrap_or_else(|e| e.into_inner()) = Some(json!({"kind": "device", "id": row.id, "label": row.label}));
        self.sessions_changed();
        Ok(row.label.clone())
    }

    pub fn now_held_by(&self, id: &str, holder: Value) {
        if let Some(session) = self.get(id) {
            *session.held_by.lock().unwrap_or_else(|e| e.into_inner()) = Some(holder);
        }
    }

    pub fn is_running_here(&self, id: &str) -> bool {
        self.get(id).is_some_and(|session| !session.finished.load(Ordering::SeqCst))
    }

    pub fn is_asking(&self, id: &str) -> bool {
        self.get(id).is_some_and(|session| session.asking.load(Ordering::SeqCst))
    }

    pub fn project_of_a_running_session(&self, id: &str) -> Option<std::path::PathBuf> {
        let session = self.get(id)?;
        if session.finished.load(Ordering::SeqCst) {
            return None;
        }
        std::fs::canonicalize(&session.project_path).ok()
    }

    pub(crate) fn coordinates_at_work(&self, id: &str, root: &std::path::Path) -> bool {
        self.project_of_a_running_session(id).as_deref() == Some(root)
            && !self
                .state_and_last_turn(id)
                .and_then(|(state, _)| crate::session::state::State::parse(&state))
                .is_some_and(crate::session::state::State::is_terminal)
    }

    pub fn project_key_of_a_running_session(&self, id: &str) -> Option<std::path::PathBuf> {
        let session = self.get(id)?;
        if session.finished.load(Ordering::SeqCst) {
            return None;
        }
        let canonical = std::fs::canonicalize(&session.project_path).ok()?;
        (crate::memory::legacy_project_path_key(&session.project_path) == crate::memory::legacy_project_path_key(&canonical.to_string_lossy())).then_some(canonical)
    }

    pub(crate) fn sessions_open_beneath(&self, root: &std::path::Path) -> Vec<String> {
        let held: Vec<Arc<Session>> = self.inner.sessions.lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
        let mut open: Vec<String> = held
            .iter()
            .filter(|session| !session.finished.load(Ordering::SeqCst) && !session.state_and_its_age().0.is_terminal())
            .filter(|session| {
                let path = std::path::Path::new(&session.project_path);
                path.starts_with(root) || std::fs::canonicalize(path).is_ok_and(|path| path.starts_with(root))
            })
            .map(|session| session.id.clone())
            .collect();
        open.sort();
        open
    }

    pub(crate) fn sessions_open_in_a_folder_holding(&self, folder: &std::path::Path) -> Vec<String> {
        let held: Vec<Arc<Session>> = self.inner.sessions.lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
        held.iter()
            .filter(|session| !session.finished.load(Ordering::SeqCst) && !session.state_and_its_age().0.is_terminal())
            .filter(|session| !session.project_path.is_empty() && crate::projects::identity::a_folder_holding(folder, std::path::Path::new(&session.project_path)))
            .map(|session| session.id.clone())
            .collect()
    }

    pub(crate) fn sessions_open_at_or_beneath(&self, folder: &std::path::Path) -> Vec<String> {
        let mut open = self.sessions_open_beneath(folder);
        open.extend(crate::projects::identity::sessions_on_disk_open_beneath(&self.home, folder));
        open.sort();
        open.dedup();
        open
    }

    pub(crate) fn sessions_open_at_or_around(&self, folder: &std::path::Path) -> Vec<String> {
        let mut open = self.sessions_open_beneath(folder);
        open.extend(self.sessions_open_in_a_folder_holding(folder));
        open.extend(crate::projects::identity::sessions_open_on_disk(&self.home)(folder));
        open.sort();
        open.dedup();
        open
    }

    pub fn project_live(&self, root: &std::path::Path) -> Vec<crate::projects::board::Live> {
        let held: Vec<Arc<Session>> = self
            .inner
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter(|session| {
                let path = std::path::Path::new(&session.project_path);
                path == root
                    || std::fs::canonicalize(path).is_ok_and(|path| path == root)
                    || session.project_identity.is_some_and(|held| the_folder_identity(root).is_some_and(|now| the_same_folder(held, now)))
            })
            .cloned()
            .collect();
        let now = crate::projects::log_clock_now();
        held.iter()
            .map(|session| {
                let pending = self.broker.outstanding(&session.id).into_iter().next();
                let (state, age) = session.state_and_its_age();
                crate::projects::board::Live {
                    session_id: session.id.clone(),
                    running: state == crate::session::state::State::Running,
                    state,
                    since: now - age.as_secs() as i64,
                    permission: pending.map(|pending| crate::projects::board::Pending { needs_user_password: pending.needs_user_password,
                        call_id: pending.call_id,
                        tool: pending.tool,
                        summary: pending.summary,
                        whole: pending.whole,
                        grant_scope: pending.grant_scope,
                        folder_scope: pending.folder_scope,
                        facts: pending.facts,
                        details: pending.details,
                        kind: pending.kind,
                        heading: pending.heading,
                        confirm: pending.confirm,
                    }),
                    question: session
                        .asking
                        .load(Ordering::SeqCst)
                        .then(|| QUESTION_OPEN.to_string()),
                }
            })
            .collect()
    }

    pub(crate) fn models_it_can_serve(&self, id: &str) -> Result<Vec<String>, String> {
        self.get(id).map(|session| session.models_it_can_serve.clone()).ok_or_else(|| self.absent_live_session(id))
    }

    pub fn status(&self, id: &str) -> Result<Value, String> {
        let Some(session) = self.get(id) else {
            let layout = crate::storage::Layout::at(&self.home);
            if crate::session::Meta::read(&layout, id).is_some_and(|meta| meta.state == crate::session::state::State::Detached) {
                return self.detached_row(id).ok_or_else(|| self.absent_live_session(id));
            }
            return Err(self.absent_live_session(id));
        };
        let mut row = session.row();
        if let Some(object) = row.as_object_mut() {
            let outstanding = self.broker.outstanding(id);
            object.insert(
                "waiting_permission".into(),
                json!(self.broker.is_waiting(id)),
            );
            object.insert(
                "pending_needs_user_password".into(),
                json!(outstanding.first().is_some_and(|p| p.needs_user_password)),
            );
            object.insert(
                "pending_confirm".into(),
                json!(outstanding.first().is_some_and(|p| p.confirm)),
            );
            object.insert(
                "pending_call_id".into(),
                outstanding
                    .first()
                    .map(|p| json!(p.call_id))
                    .unwrap_or(Value::Null),
            );
            object.insert(
                "pending_tool".into(),
                outstanding
                    .first()
                    .map(|p| json!(p.tool))
                    .unwrap_or(Value::Null),
            );
            object.insert(
                "pending_kind".into(),
                outstanding
                    .first()
                    .map(|p| json!(p.kind))
                    .unwrap_or(Value::Null),
            );
            object.insert(
                "pending_facts".into(),
                outstanding
                    .first()
                    .map(|p| json!(p.facts))
                    .unwrap_or(Value::Null),
            );
            let (asking, question, answer_is_secret) = session.the_question_now();
            object.insert("asking".into(), json!(asking));
            let (input_waiting, answer_awaited, input_consumed) = {
                let input = session.input.lock().unwrap_or_else(|e| e.into_inner());
                (session.input_waiting.load(Ordering::SeqCst), session.answer_awaited.load(Ordering::SeqCst), input.consumed)
            };
            object.insert("input_waiting".into(), json!(input_waiting));
            object.insert("answer_awaited".into(), json!(answer_awaited));
            object.insert("input_consumed".into(), json!(input_consumed));
            object.insert("question".into(), json!(question));
            object.insert("answer_is_secret".into(), json!(answer_is_secret));
            object.insert(
                "readouts".into(),
                session
                    .readouts
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone()
                    .unwrap_or(Value::Null),
            );
            let layout = crate::storage::Layout::at(&self.home);
            let spent = crate::cli::usage_cmd::for_session(&layout, None, id);
            object.insert(
                "tokens".into(),
                json!({
                    "prompt": spent.as_ref().and_then(|s| s.prompt_tokens()),
                    "completion": spent.as_ref().and_then(|s| s.completion_tokens()),
                    "total": spent.as_ref().and_then(|s| s.total_tokens()),
                    "total_missing": spent.as_ref().map(|s| s.count_summary("total_tokens").missing),
                }),
            );
            object.insert("gates".into(), gates_from_the_log(&layout, id));
            object.insert("admission_notice".into(), json!(self.admission_notice(id)));
            let in_control = session.clients.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|client| client.role() == Role::Interactive).map(|client| in_control_kind(client));
            object.insert("in_control".into(), json!(in_control));
        }
        Ok(row)
    }

    pub fn latest_for_project(&self, project_path: &str) -> Option<String> {
        let sessions = self
            .inner
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        sessions
            .values()
            .filter(|s| s.project_path == project_path)
            .filter(|s| !s.state().is_terminal())
            .max_by_key(|s| s.started)
            .map(|s| s.id.clone())
    }

    pub fn next_client_id(&self) -> u64 {
        self.inner.next_client_id.fetch_add(1, Ordering::SeqCst)
    }

    pub fn first_client_id(&self, id: &str) -> Option<u64> {
        let session = self.get(id)?;
        match session.first_client_id.load(Ordering::SeqCst) {
            NO_FIRST_CLIENT => None,
            client_id => Some(client_id),
        }
    }

    pub fn reconnect_mcp(
        &self,
        id: &str,
        server: &str,
        timeout: Duration,
    ) -> Result<Value, String> {
        let session = self
            .get(id)
            .ok_or_else(|| self.absent_live_session(id))?;
        if session.headless_parent.is_some() { return Err(format!("Session {id} is a headless child and cannot accept MCP reconnect commands.")); }
        if session.state().is_terminal() {
            return Err(format!(
                "Session {id} is {} and has no MCP servers to reconnect.",
                session.state().as_str()
            ));
        }

        let call_id = format!("ctl_{}", &crate::session::live::new_id()[2..]);
        let (tx, rx) = std::sync::mpsc::channel();
        let mut args = serde_json::Map::new();
        args.insert("server".into(), json!(server));
        session.push_external(
            crate::mcp::ExternalCall {
                call_id,
                client: "cli".to_string(),
                client_name: "cli".to_string(),
                tool: crate::mcp::RECONNECT_CONTROL.to_string(),
                args,
            },
            tx,
        );
        rx.recv_timeout(timeout).map_err(|err| match err {
            std::sync::mpsc::RecvTimeoutError::Timeout => format!("Session {id} did not answer within {timeout:?}."),
            std::sync::mpsc::RecvTimeoutError::Disconnected => {
                format!("Session {id} ended before it answered; nothing was reconnected.")
            }
        })
    }

    pub fn takes_external_calls(&self, id: &str) -> Result<(), String> {
        let session = self
            .get(id)
            .ok_or_else(|| self.absent_live_session(id))?;
        if session.headless_parent.is_some() { return Err(format!("Session {id} is a headless child and cannot accept external tool calls.")); }
        if session.state().is_terminal() {
            return Err(format!(
                "Session {id} is {} and cannot run tools.",
                session.state().as_str()
            ));
        }
        Ok(())
    }

    pub(crate) fn take_canary_control(&self, id: &str) -> Option<crate::mcp::ExternalCall> {
        let session = self.get(id)?;
        let mut queue = session.external.lock().unwrap_or_else(|e| e.into_inner());
        let at = queue.iter().position(|call| call.client == "canary rule" && call.call_id.starts_with("canary_"))?;
        let call = queue.remove(at)?;
        drop(queue);
        session.external_waiting.lock().unwrap_or_else(|e| e.into_inner()).remove(&call.call_id);
        Some(call)
    }

    #[cfg(test)]
    pub(crate) fn request_canary_control(&self, id: &str, canary_id: &str, rule: &str, tool: &str, args: serde_json::Map<String, Value>) -> Result<(), String> {
        self.request_canary_control_identified(id, canary_id, rule, tool, args, &format!("canary_{}", crate::session::live::new_id()))
    }

    pub(crate) fn canary_session_is_live(&self, id: &str) -> bool {
        self.get(id).is_some_and(|session| !session.finished.load(Ordering::SeqCst) && !session.state().is_terminal() && session.state() != crate::session::state::State::Detached)
    }

    pub(crate) fn request_canary_control_identified(&self, id: &str, canary_id: &str, rule: &str, tool: &str, args: serde_json::Map<String, Value>, identity: &str) -> Result<(), String> {
        let session = self.get(id).ok_or_else(|| self.absent_live_session(id))?;
        if !self.canary_session_is_live(id) {
            return Err("The canary will not run this control: its creating session is not live in this daemon. Attach to that session and use its ordinary job control. The operator can attach it.".into());
        }
        if session.external.lock().unwrap_or_else(|why| why.into_inner()).iter().any(|call| call.call_id == identity) { return Ok(()); }
        let reading = crate::session::reading::of_session(&crate::storage::Layout::at(&self.home), id)
            .map_err(|why| format!("The canary control record could not be checked: {why}. The operator repairs the session log and retries."))?;
        if !reading.is_whole() { return Err("The canary control record is incomplete. The operator repairs the session log before retrying.".into()); }
        if reading.events.iter().any(|event| event.event_type == "tool_call" && event.payload.get("call_id").and_then(Value::as_str) == Some(identity)) { return Ok(()); }
        let mut queue = session.external.lock().unwrap_or_else(|why| why.into_inner());
        if queue.iter().any(|call| call.call_id == identity) { return Ok(()); }
        queue.push_back(crate::mcp::ExternalCall { call_id:identity.to_string(), client:"canary rule".into(), client_name:serde_json::json!({"canary_id":canary_id,"rule":rule}).to_string(), tool:tool.to_string(), args });
        drop(queue);
        let _input = session.input.lock().unwrap_or_else(|why| why.into_inner());
        session.ready.notify_all();
        Ok(())
    }

    pub fn external_call(
        &self,
        id: &str,
        client: &str,
        client_name: &str,
        tool: &str,
        args: serde_json::Map<String, Value>,
        timeout: Duration,
        notice: &dyn Fn(&str),
        disconnected: &dyn Fn() -> bool,
    ) -> Result<Value, String> {
        self.takes_external_calls(id)?;
        let session = self
            .get(id)
            .ok_or_else(|| self.absent_live_session(id))?;

        let call_id = format!("mcp_{}", &crate::session::live::new_id()[2..]);
        let (tx, rx) = std::sync::mpsc::channel();
        session.push_external(
            crate::mcp::ExternalCall {
                call_id: call_id.clone(),
                client: client.to_string(),
                client_name: client_name.to_string(),
                tool: tool.to_string(),
                args,
            },
            tx,
        );

        let started = Instant::now();
        let mut notified = false;
        let received = loop {
            if disconnected() {
                session.external_waiting.lock().unwrap_or_else(|e| e.into_inner()).remove(&call_id);
                return Err("The client disconnected while its call was waiting. The session continues; its log records the answer.".into());
            }
            if !timeout.is_zero() && started.elapsed() >= timeout { break Err(std::sync::mpsc::RecvTimeoutError::Timeout); }
            if timeout.is_zero() && !notified && started.elapsed() >= Duration::from_secs(300) {
                notice("This call has taken more than 300 s; it is still running.");
                notified = true;
            }
            let slice = if timeout.is_zero() { Duration::from_millis(100) } else { Duration::from_millis(100).min(timeout.saturating_sub(started.elapsed())) };
            match rx.recv_timeout(slice) {
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                answer => break answer,
            }
        };
        match received {
            Ok(payload) => Ok(payload),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                session
                    .external_waiting
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&call_id);
                Err(format!(
                    "`{tool}` got no answer: session {id} let go of the call before it finished, \
                     most often because the session ended. `resolute log {id}` shows how far it got."
                ))
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                session
                    .external_waiting
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&call_id);
                Err(format!(
                    "`{tool}` did not finish within {}s. The call may still be running or \
                     waiting for the operator to approve it; `resolute log {id}` will show \
                     how it ended.",
                    timeout.as_secs()
                ))
            }
        }
    }
}

impl SessionSupervisor for Registry {
    fn active_count(&self) -> usize {
        self.inner
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter(|s| !s.finished.load(Ordering::SeqCst))
            .count()
    }

    fn working_count(&self) -> usize {
        self.inner
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter(|s| !s.finished.load(Ordering::SeqCst))
            .filter(|s| {
                use crate::session::state::State;
                matches!(s.state(), State::Created | State::Queued | State::Running)
            })
            .count()
    }

    fn detached_count(&self) -> usize {
        self.inner
            .detached
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    fn notify_shutdown(&self) {
        let _ = self
            .lifecycle
            .advance(super::state::LifecycleState::Draining);
        let sessions = self
            .inner
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for session in sessions.values() {
            session.broadcast_all(&ServerMessage::Said { input_id: None, kind: None,
                session_id: session.id.clone(),
                text: SHUTTING_DOWN_SAID.to_string(),
                answer_is_secret: false,
            });
        }
    }

    fn detach_remaining(&self) -> Vec<DetachedSession> {
        let sessions: Vec<Arc<Session>> = self
            .inner
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        let mut detached = Vec::new();
        let mut idle = Vec::new();
        for session in sessions {
            if session.finished.load(Ordering::SeqCst) {
                continue;
            }
            idle.push(Arc::clone(&session));
            if session.stopped_for_good() {
                continue;
            }
            session.shutdown_detached.store(true, Ordering::SeqCst);
            if session.headless_parent.is_some() {
                session.set_state(crate::session::state::State::Detached);
                session.stop_for_good();
                self.broker.cancel(&session.id, "the daemon is shutting down");
                session.close_input();
                detached.push(DetachedSession {
                    id: session.id.clone(),
                    reason: DetachReason::Shutdown,
                });
                continue;
            }
            session.set_state(crate::session::state::State::Detached);
            session.stop_for_good();
            self.broker
                .cancel(&session.id, "the daemon is shutting down");
            session.close_input();
            session.set_state(crate::session::state::State::Detached);
            detached.push(DetachedSession {
                id: session.id.clone(),
                reason: DetachReason::Shutdown,
            });
        }
        let deadline = std::time::Instant::now() + SESSIONS_RECORD_THEIR_DETACH_WITHIN;
        while idle.iter().any(|session| !session.finished.load(Ordering::SeqCst))
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        detached
    }

    fn recover_crashed(&self) -> Vec<DetachedSession> {
        let layout = crate::storage::Layout::at(&self.home);
        let mut recovered = Vec::new();
        let Ok(listing) = std::fs::read_dir(layout.sessions()) else {
            return recovered;
        };
        for entry in listing.filter_map(Result::ok) {
            let id = entry.file_name().to_string_lossy().to_string();
            if let Err(why) = crate::session::Meta::check_file_format(&layout, &id) {
                crate::daemon::log::fault(&layout, &format!("Cannot record crash recovery for session {id}: {why} The session was not reported as recovered."));
                continue;
            }
            let Some(meta) = crate::session::Meta::read_logged(&layout, &id) else {
                continue;
            };
            if let Err(why) = meta.compatible() {
                crate::daemon::log::fault(&layout, &format!("Cannot record crash recovery for session {id}: {why} The session was not reported as recovered; update Resolute before resuming."));
                continue;
            }
            let left_before_it_ran = matches!(meta.state, crate::session::state::State::Queued | crate::session::state::State::Created);
            if !meta.state.is_detachable() && !left_before_it_ran {
                continue;
            }
            let recovered_session = crate::session::live::LiveSession::resume(
                &layout, crate::storage::perms::Policy::default(), 4096, &id,
            ).and_then(|mut session| {
                session.detach(crate::session::state::Reason::CrashRecovery).map_err(|err| err.to_string())
            });
            if let Err(why) = recovered_session {
                crate::daemon::log::fault(&layout, &format!("Cannot record crash recovery for session {id}: {why}. The session was not reported as recovered; repair its log before resuming."));
                continue;
            }
            self.inner
                .detached
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(id.clone());
            recovered.push(DetachedSession {
                id,
                reason: DetachReason::CrashRecovery,
            });
        }
        recovered.sort_by(|a, b| a.id.cmp(&b.id));
        recovered
    }
}

fn gates_from_the_log(layout: &crate::storage::Layout, id: &str) -> Value {
    let reading = match crate::session::reading::of_session(layout, id) {
        Ok(reading) => reading,
        Err(err) => return json!({"unreadable": format!("The session log could not be read, so which gate it is at is not known: {err}")}),
    };
    let mut current = Value::Null;
    let mut locked: Vec<String> = Vec::new();
    for event in &reading.events {
        let gate = || {
            event
                .payload
                .get("gate")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        match event.event_type.as_str() {
            "gate_change" => {
                current = json!({
                    "gate": event.payload.get("to_gate").cloned().unwrap_or(Value::Null),
                    "mode": event.payload.get("mode").cloned().unwrap_or(Value::Null),
                });
            }
            "lock_engaged" => {
                let held = gate();
                if !locked.contains(&held) {
                    locked.push(held);
                }
            }
            "lock_released" => {
                let held = gate();
                locked.retain(|gate| *gate != held);
            }
            _ => {}
        }
    }
    json!({"current": current, "locked": locked})
}

fn relay_size_limited(payload: &Value, limit: usize) -> Value {
    let tool = payload.get("tool").and_then(Value::as_str).unwrap_or("");
    if crate::mcp::stdio::split_qualified(tool).is_none() {
        return payload.clone();
    }
    let Some(result) = payload.get("result") else {
        return payload.clone();
    };
    let body = result.to_string();
    let seq = payload.get("seq").and_then(Value::as_u64).unwrap_or(0);
    let verified = crate::sandbox::redaction::Redactor::new();
    match crate::mcp::broker::stub_before_return(body.len(), limit, tool, seq, &body, &verified) {
        Some(stub) => {
            let mut out = payload.clone();
            if let Some(map) = out.as_object_mut() {
                map.insert("result".into(), Value::String(stub));
                map.insert("result_stubbed".into(), Value::Bool(true));
                map.insert("result_size".into(), Value::from(body.len() as u64));
            }
            out
        }
        None => payload.clone(),
    }
}

fn resident_kb() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|kb| kb.parse().ok())
}

static CHAT_TICKETS: AtomicU64 = AtomicU64::new(0);

pub const SHUTTING_DOWN_SAID: &str = "The daemon is stopping, so this session is being detached.";

#[cfg(test)]
mod stop_admission_tests {
    use super::*;
    use std::os::unix::process::CommandExt;

    fn registered_and_left_running(registry: Registry, tag: &str) -> bool {
        std::thread::spawn({
            let tag = tag.to_string();
            move || {
                let _entered = WorkerRegistry::enter(registry);
                let _owner = crate::sandbox::kill::own_processes_scoped(&format!("kill-tree-stop-{tag}"));
                let mut child = std::process::Command::new("/bin/sleep")
                    .arg("30")
                    .process_group(0)
                    .spawn()
                    .expect("a stand-in tool");
                crate::sandbox::kill::register_child(child.id());
                crate::sandbox::kill::forget_child(child.id());
                let deadline = Instant::now() + Duration::from_millis(1000);
                while child.try_wait().expect("the tool can be asked about").is_none() && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(10));
                }
                let running = child.try_wait().expect("the tool can be asked about").is_none();
                let _ = child.kill();
                let _ = child.wait();
                running
            }
        })
        .join()
        .expect("the worker thread")
    }

    #[test]
    fn a_tool_a_stopping_daemons_session_registers_is_killed_and_one_before_the_stop_is_not() {
        let home = crate::storage::scratch::root().join(format!("resolute-stop-admission-{}", std::process::id()));
        let running = Registry::new(home.clone(), Broker::new());
        assert!(
            registered_and_left_running(running, "before"),
            "the control failed: a tool registered while the daemon was running was killed"
        );
        let stopping = Registry::new(home, Broker::new());
        stopping.stop_admitting_tools();
        assert!(
            !registered_and_left_running(stopping, "after"),
            "a tool registered after its daemon began stopping kept running, so the stop's sweep left it behind"
        );
    }
}

pub(crate) fn reserve_agent_child_slot(layout: &crate::storage::Layout, parent: &str) -> Result<Option<crate::agents::inflight::Running>, String> {
    let mut id = parent.to_string();
    let mut seen = std::collections::HashSet::new();
    loop {
        if seen.len() >= crate::session::subagent::NESTING_WARN_DEPTH as usize {
            return Err(format!("The child's parent-session ancestry exceeds the {}-session nesting limit. The operator must start a new top-level session before spawning again.", crate::session::subagent::NESTING_WARN_DEPTH));
        }
        if !seen.insert(id.clone()) { return Err(format!("The child's parent-session ancestry contains a cycle at session `{id}` within the {}-session nesting limit. The operator must repair the parent-session records or start a new top-level session.", crate::session::subagent::NESTING_WARN_DEPTH)); }

        use std::io::{BufRead, Read};
        use std::os::unix::fs::OpenOptionsExt;
        const MAX_START_BYTES: u64 = 64 * 1024 * 1024;
        let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(layout.session_events(&id)).map_err(|why| format!("The child cannot check its agent's session limit from session `{id}`: {why}. The operator must restore the parent session log before spawning again."))?;
        if !file.metadata().map_err(|why| why.to_string())?.is_file() {
            return Err("The child's parent log is not a regular file, so its agent session limit cannot be checked. The operator must restore the session log as a regular file before spawning again.".into());
        }
        let mut bytes = Vec::new();
        std::io::BufReader::new(file.take(MAX_START_BYTES + 1)).read_until(b'\n', &mut bytes)
            .map_err(|why| format!("The child cannot read its parent's session start: {why}"))?;
        if bytes.len() as u64 > MAX_START_BYTES {
            return Err("The parent's session-start record exceeds the 64 MiB byte limit, so its child was not started.".into());
        }
        let text = std::str::from_utf8(&bytes).map_err(|why| format!("The parent's session start is not UTF-8: {why}"))?;
        let start = crate::events::Event::from_json(text).map_err(|why| format!("The parent's session start cannot be read: {why}"))?;
        if start.event_type != "session_start" || start.session != id {
            return Err(format!("The child's parent log has no matching session start for `{id}`, so its agent session limit cannot be checked. The operator must restore that session's start record before spawning again."));
        }
        if let Some(name) = start.payload.get("agent").and_then(Value::as_str).filter(|name| !name.is_empty()) {
            let agent = crate::agents::builtin::agent(layout, name)
                .ok_or_else(|| format!("Agent `{name}` is no longer installed, so its child was not started."))?;
            return reserve_agent_slot(layout.root(), name, agent.runtime.max_concurrent_sessions)
                .map(|running| Some(running.into_spawned_child()));
        }
        match start.payload.get("parent_session").and_then(Value::as_str) {
            Some(parent) => id = parent.to_string(),
            None => return Ok(None),
        }
    }
}

fn reserve_agent_slot(home: &std::path::Path, name: &str, limit: u32) -> Result<crate::agents::inflight::Running, String> {
    #[cfg(test)]
    { reserve_an_agent_session(home, name, limit, &|| {}) }
    #[cfg(not(test))]
    { reserve_an_agent_session(home, name, limit) }
}

fn reserve_an_agent_session(home: &std::path::Path, name: &str, limit: u32, #[cfg(test)] before_reserve: &dyn Fn()) -> Result<crate::agents::inflight::Running, String> {
    #[cfg(test)]
    before_reserve();
    let reserved = crate::agents::inflight::reserve_under(home, name);
    let open = reserved.open_before;
    if open >= limit {
        return Err(format!("`{name}` already has {open} session(s) working, which is its `max_concurrent_sessions`, so another was not started. `resolute sessions` lists them; end one, or raise `max_concurrent_sessions` in its manifest. The manual explains this under \"When a session or worker cannot start\"."));
    }
    Ok(reserved.running)
}

fn clear_detached_status(row: &mut Value) {
    for field in ["worker_running", "waiting_permission", "waiting_on_question", "asking", "input_waiting", "pending_confirm", "answer_is_secret"] {
        row[field] = json!(false);
    }
    row["clients"] = json!(0);
    for field in ["pending_call_id", "pending_tool", "pending_kind", "pending_facts", "question"] {
        row[field] = Value::Null;
    }
}

fn keep_detached_status(layout: &crate::storage::Layout, id: &str, mut row: Value) -> std::io::Result<()> {
    clear_detached_status(&mut row);
    let path = layout.session(id).join("daemon_state.json");
    crate::storage::atomic::write_replace(&path, row.to_string().as_bytes(), crate::storage::perms::Policy::configured_for_operator(), crate::storage::perms::Class::Data)
}

#[cfg(test)]
mod tests {
    #[test]
    fn input_header_waits_for_a_live_sessions_first_input() {
        for typed in [false, true] {
            let mut rig = rig(if typed { "first-header-typed" } else { "first-header-composed" });
            rig.registry = Registry::with_limit(rig.dir.join("home"), Broker::new(), 1);
            let project = rig.dir.join("proj").display().to_string();
            let holder = rig.registry.start(&project, None, None).unwrap();
            let sink = Arc::new(Collector::default());
            let id = rig.registry.start(&project, Some((View::Rendered, sink, 80, 24)), Some("first task".into())).unwrap();
            let session = rig.registry.get(&id).unwrap();
            assert_eq!(session.state(), crate::session::state::State::Queued);
            let client = session.clients.lock().unwrap()[0].id;
            let path = crate::storage::Layout::at(rig.dir.join("home")).session_events(&id);
            let start: Value = serde_json::from_str(std::fs::read_to_string(&path).unwrap().lines().next().unwrap()).unwrap();
            assert_eq!(start["type"], "session_start", "start published before its header was written");
            let mut settled = (std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0), Instant::now());
            let settling = Instant::now();
            while settled.1.elapsed() < Duration::from_millis(300) && settling.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(25));
                let now = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
                if now != settled.0 { settled = (now, Instant::now()); }
            }
            let kept = rig.dir.join("kept-events");
            std::fs::rename(&path, &kept).unwrap();
            let before = rig.registry.input_received(&id).unwrap();
            let registry = rig.registry.clone();
            let asked = id.clone();
            let (entered, entering) = std::sync::mpsc::channel();
            let worker = std::thread::spawn(move || {
                entered.send(()).unwrap();
                let at = Instant::now();
                let result = if typed { registry.input(&asked, client, "/help") } else { registry.input_the_daemon_composed(&asked, "/help") };
                (result, at.elapsed())
            });
            entering.recv_timeout(Duration::from_secs(2)).unwrap();
            std::thread::sleep(Duration::from_millis(100));
            let while_missing = rig.registry.input_received(&id).unwrap();
            std::fs::write(&path, b"").unwrap();
            std::thread::sleep(Duration::from_millis(100));
            let while_empty = rig.registry.input_received(&id).unwrap();
            std::fs::write(&path, b"{").unwrap();
            std::thread::sleep(Duration::from_millis(100));
            let while_partial = rig.registry.input_received(&id).unwrap();
            std::fs::rename(&kept, &path).unwrap();
            let (result, waited) = worker.join().unwrap();
            let after = rig.registry.input_received(&id).unwrap();
            rig.registry.kill(&id, true).unwrap();
            rig.registry.kill(&holder, true).unwrap();
            assert!(result.is_ok(), "first input was lost in the start-header window: {result:?}");
            assert_eq!([while_missing, while_empty, while_partial], [before; 3], "input was queued before its start header was written");
            assert_eq!(after, before + typed_line("/help").len() as u64, "the first input was lost or duplicated");
            assert!(waited >= Duration::from_millis(250) && waited < Duration::from_secs(2), "{waited:?}");
        }
    }

    #[test]
    fn input_header_not_written_yet_refuses_after_a_bounded_wait() {
        let rig = rig("header-not-written");
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the live session");
        let path = crate::storage::Layout::at(rig.dir.join("home")).session_events(&id);
        let kept = rig.dir.join("kept-events");
        std::fs::rename(&path, &kept).unwrap();
        let before = rig.registry.input_received(&id).unwrap();
        let at = Instant::now();
        let result = rig.registry.input_the_daemon_composed(&id, "/help");
        let waited = at.elapsed();
        let after = rig.registry.input_received(&id).unwrap();
        std::fs::rename(&kept, &path).unwrap();
        let retry = rig.registry.input_the_daemon_composed(&id, "/help");
        rig.registry.kill(&id, true).unwrap();
        let why = result.expect_err("input was queued without its header");
        assert!(why.contains("is not written yet") && why.contains("Try again") && why.contains(&path.display().to_string()), "{why}");
        assert!(!why.contains("Repair") && !why.contains("restore"), "{why}");
        assert_eq!(before, after, "a timed-out input was queued");
        assert!(retry.is_ok(), "the input could not be retried after the header appeared: {retry:?}");
        assert!(waited >= Duration::from_millis(1900) && waited < Duration::from_secs(3), "{waited:?}");
    }

    #[test]
    fn input_header_arriving_late_still_checks_agent_update_admission() {
        let rig = rig("late-header-admission");
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the live session");
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let mut record = crate::agents::index::Record::registered("local-agent");
        record.state = crate::agents::lifecycle::State::Updating;
        let index = crate::agents::index::path(&layout);
        std::fs::create_dir_all(index.parent().unwrap()).unwrap();
        std::fs::write(&index, format!("{}\n", record.to_json())).unwrap();
        let path = layout.session_events(&id);
        let kept = rig.dir.join("kept-events");
        std::fs::rename(&path, &kept).unwrap();
        let before = rig.registry.input_received(&id).unwrap();
        let registry = rig.registry.clone();
        let asked = id.clone();
        let (entered, entering) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            entered.send(()).unwrap();
            registry.input_the_daemon_composed(&asked, "/help")
        });
        entering.recv_timeout(Duration::from_secs(2)).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        std::fs::write(&path, b"{\"payload\":{\"agent\":\"local-agent\"}}\n").unwrap();
        let result = worker.join().unwrap();
        let after = rig.registry.input_received(&id).unwrap();
        std::fs::rename(&kept, &path).unwrap();
        rig.registry.kill(&id, true).unwrap();
        let why = result.expect_err("the late header hid its agent from admission");
        assert!(why.contains("Agent `local-agent` has an update held or running"), "{why}");
        assert_eq!(before, after, "input passed an updating agent's admission check");
    }

    #[test]
    fn composed_input_refuses_a_pipe_in_its_session_header() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"{\"payload\":{\"agent\":\"local-agent\"}}\n", |fixture, fifo| {
            let dir = fixture.parent().unwrap().join("registry-home");
            std::fs::create_dir_all(dir.join("home")).unwrap();
            std::fs::create_dir_all(dir.join("proj")).unwrap();
            let registry = super::Registry::new(dir.join("home"), super::super::perm::Broker::new());
            let rig = Rig { dir, registry };
            let layout = crate::storage::Layout::at(rig.dir.join("home"));
            let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
            let session = rig.registry.get(&id).unwrap();
            wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the live header control");
            let mut record = crate::agents::index::Record::registered("local-agent");
            record.state = crate::agents::lifecycle::State::Updating;
            let index = crate::agents::index::path(&layout);
            std::fs::create_dir_all(index.parent().unwrap()).unwrap();
            std::fs::write(&index, format!("{}\n", record.to_json())).unwrap();
            let target = layout.session_events(&id);
            let kept = rig.dir.join("kept-events");
            std::fs::rename(&target, &kept).unwrap();
            std::fs::rename(fixture, &target).unwrap();
            let before = session.input.lock().unwrap_or_else(|why| why.into_inner()).queue.len();
            let result = rig.registry.input_the_daemon_composed(&id, "/help");
            let after = session.input.lock().unwrap_or_else(|why| why.into_inner()).queue.len();
            std::fs::rename(&target, fixture).unwrap();
            std::fs::rename(&kept, &target).unwrap();
            rig.registry.kill(&id, true).unwrap();
            let why = result.expect_err("input was queued without its agent admission check");
            if fifo {
                assert!(why.contains("not a regular file") && why.contains(&target.display().to_string()), "{why}");
            } else {
                assert!(why.contains("Agent `local-agent` has an update held or running"), "{why}");
            }
            assert_eq!(after, before, "refused input reached the session queue");
        });
    }


    #[test]
    fn a_folder_a_session_ran_in_is_not_a_project_the_page_knows_until_it_is_made_one() {
        let home = crate::storage::scratch::root().join(format!("listed-record-{}", crate::session::live::new_id()));
        let project = home.join("worked-in");
        std::fs::create_dir_all(&project).unwrap();
        let layout = crate::storage::Layout::at(&home);
        std::fs::create_dir_all(layout.session("s_terminal")).unwrap();
        let registry = super::Registry::new(home.clone(), super::super::perm::Broker::new());
        let before = registry.is_a_project_it_knows(&project);
        let mut log = crate::events::log::EventLog::open(&layout, "s_terminal", crate::storage::perms::Policy::default(), crate::events::log::DEFAULT_INLINE_THRESHOLD_BYTES).unwrap();
        let payload = serde_json::json!({"project_path": project.display().to_string(), "model_id": "probe/model", "agent": "probe", "config_snapshot": {}, "pid": 1});
        log.append(crate::events::Event::new(0, "2020-01-01T00:00:00Z", "s_terminal", "session_start", payload.as_object().cloned().unwrap())).unwrap();
        let ran_in = registry.is_a_project_it_knows(&project);
        std::thread::sleep(std::time::Duration::from_millis(20));
        crate::projects::identity::listed_as(&home, &project).unwrap();
        let made = registry.is_a_project_it_knows(&project);
        std::fs::remove_dir_all(&home).unwrap();
        assert!(!before, "the control failed: a folder no session ran in was known");
        assert!(made, "the control failed: a folder made a project is not known to pages");
        assert!(!ran_in, "a folder a session ran in is known to pages as a project although Resolute does not list it");
    }

    #[test]
    fn a_page_project_check_builds_the_project_list_once_until_a_project_or_session_is_added() {
        let home = crate::storage::scratch::root().join(format!("listed-once-{}", crate::session::live::new_id()));
        let project = home.join("project");
        let later = home.join("later");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&later).unwrap();
        std::fs::create_dir_all(home.join("sessions")).unwrap();
        std::fs::write(home.join(crate::projects::KNOWN_FILE), serde_json::to_string(&[project.display().to_string()]).unwrap()).unwrap();
        let registry = super::Registry::new(home.clone(), super::super::perm::Broker::new());
        super::PROJECT_LISTS_BUILT.with(|count| count.set(0));
        let known: Vec<bool> = (0..5).map(|_| registry.is_a_project_it_knows(&project)).collect();
        let built = super::PROJECT_LISTS_BUILT.with(std::cell::Cell::get);
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(home.join(crate::projects::KNOWN_FILE), serde_json::to_string(&[project.display().to_string(), later.display().to_string()]).unwrap()).unwrap();
        let listed_later = registry.is_a_project_it_knows(&later);
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::create_dir_all(home.join("sessions").join("s_new")).unwrap();
        registry.is_a_project_it_knows(&project);
        let rebuilt = super::PROJECT_LISTS_BUILT.with(std::cell::Cell::get);
        std::fs::remove_dir_all(&home).unwrap();
        assert_eq!(known, [true; 5], "the control failed: a listed project was not known");
        assert_eq!(built, 1, "five page checks of one project built the whole project list {built} times");
        assert!(listed_later, "a project listed after the list was built was not seen by the next check");
        assert_eq!(rebuilt, 3, "the list was not built again exactly once for the newly listed project and once for the new session folder: {rebuilt}");
    }

    #[test]
    fn a_page_project_check_drops_a_project_once_it_is_removed_or_the_list_of_removed_projects_cannot_be_read() {
        let home = crate::storage::scratch::root().join(format!("listed-removed-{}", crate::session::live::new_id()));
        let project = home.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(home.join("sessions")).unwrap();
        std::fs::write(home.join(crate::projects::KNOWN_FILE), serde_json::to_string(&[project.display().to_string()]).unwrap()).unwrap();
        let registry = super::Registry::new(home.clone(), super::super::perm::Broker::new());
        let before = registry.is_a_project_it_knows(&project);
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(home.join(crate::projects::REMOVED_FILE), serde_json::to_string(&[project.display().to_string()]).unwrap()).unwrap();
        let removed = registry.is_a_project_it_knows(&project);
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(home.join(crate::projects::REMOVED_FILE), "not a list").unwrap();
        let unreadable = registry.is_a_project_it_knows(&project);
        std::fs::remove_file(home.join(crate::projects::REMOVED_FILE)).unwrap();
        let still_removed = registry.is_a_project_it_knows(&project);
        crate::projects::identity::listed_as(&home, &project).unwrap();
        crate::projects::identity::stands(&home, &project, crate::projects::identity::Status::Project).unwrap();
        let back = registry.is_a_project_it_knows(&project);
        std::fs::remove_dir_all(&home).unwrap();
        assert!(before && back, "the control failed: a listed project with no list of removed projects was not known");
        assert!(!removed, "a project recorded as removed after the project list was built is still one a page reads");
        assert!(!unreadable, "with the list of removed projects unreadable, a project that may have been removed is still one a page reads");
        assert!(!still_removed, "a removed project came back when the old list of removed folders was deleted, though its status is held with its id");
    }

    fn control_read_chars() -> u64 {
        let text = crate::security::outbound::read_text_within(std::path::Path::new("/proc/thread-self/io"), 2048).unwrap();
        text.lines().find_map(|line| line.strip_prefix("rchar:").and_then(|value| value.trim().parse().ok())).unwrap()
    }

    #[test]
    fn unchanged_device_control_does_not_read_the_book_on_every_key_batch() {
        let home = crate::storage::scratch::root().join(format!("control-book-{}", crate::session::live::new_id()));
        let device = paired(&home, "Work window");
        let sink = a_device_sink(&device);
        let bytes = std::fs::metadata(super::super::devices::book_path(&home)).unwrap().len();
        let before = control_read_chars();
        for _ in 0..64 { assert_eq!(super::control_level(sink.as_ref(), &home), super::super::levels::Level::Admin); }
        let read = control_read_chars() - before;
        std::fs::remove_dir_all(&home).unwrap();
        assert!(read <= bytes * 2 + 2048, "unchanged control read {read} bytes for a {bytes}-byte book over 64 key batches");
    }

    #[test]
    fn a_control_read_error_keeps_the_last_good_level_and_changes_are_rechecked() {
        let home = crate::storage::scratch::root().join(format!("control-last-good-{}", crate::session::live::new_id()));
        let device = paired(&home, "Work window");
        let sink = a_device_sink(&device);
        let path = super::super::devices::book_path(&home);
        let good = std::fs::read(&path).unwrap();
        assert_eq!(super::control_level(sink.as_ref(), &home), super::super::levels::Level::Admin);
        std::fs::write(&path, "not a device book").unwrap();
        let unread = super::control_level(sink.as_ref(), &home);
        let authority = sink.remote_level(&home);
        std::fs::write(&path, good).unwrap();
        let repaired = super::control_level(sink.as_ref(), &home);
        super::super::devices::set_level(&home, &device, super::super::levels::Level::Read).unwrap();
        let lowered = super::control_level(sink.as_ref(), &home);
        super::super::devices::take_off(&home, &device).unwrap();
        let removed = super::control_level(sink.as_ref(), &home);
        std::fs::remove_file(&path).unwrap();
        let absent = super::control_level(sink.as_ref(), &home);
        std::fs::remove_dir_all(&home).unwrap();
        assert_eq!(unread, super::super::levels::Level::Admin, "an unreadable book flapped control instead of retaining the last recognized level");
        assert_eq!(authority, Some(super::super::levels::Level::Read), "the control cache granted authority while the actual device book was unreadable");
        assert_eq!(repaired, super::super::levels::Level::Admin);
        assert_eq!(lowered, super::super::levels::Level::Admin);
        assert_eq!(removed, super::super::levels::Level::Read);
        assert_eq!(absent, super::super::levels::Level::Read);
    }

    #[test]
    fn control_passes_to_the_first_equally_approved_window() {
        let rig = rig("highest-controller");
        let home = rig.dir.join("home");
        let lower = paired(&home, "Work window");
        let higher = paired(&home, "Admin window");
        super::super::devices::set_level(&home, &higher, super::super::levels::Level::Admin).unwrap();
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the session to wait for input");
        rig.registry.attach_as(&id, 100, View::Rendered, Arc::new(Collector::default()), 80, 24, Remedy::Command).unwrap();
        rig.registry.attach_as(&id, 101, View::Rendered, a_device_sink(&lower), 80, 24, Remedy::Command).unwrap();
        let page = a_device_sink(&higher);
        rig.registry.attach_as(&id, 102, View::Events, page.clone(), 80, 24, Remedy::Command).unwrap();
        assert_eq!(rig.registry.interactive_client_id(&id), Some(100), "attaching a more capable window seized occupied control");
        rig.registry.detach_client(&id, 100, CLIENT_LEFT);
        let holder = rig.registry.interactive_client_id(&id);
        let typed = rig.registry.input(&id, 101, "/help");
        let _ = rig.registry.kill(&id, true);
        assert_eq!(holder, Some(101), "equally approved windows did not retain attach order");
        assert!(typed.is_ok());
    }

    #[test]
    fn control_is_reoffered_when_its_holder_is_removed() {
        let rig = rig("lowered-controller");
        let home = rig.dir.join("home");
        let first = paired(&home, "First window");
        let next = paired(&home, "Next window");
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the session to wait for input");
        let original = a_device_sink(&first);
        rig.registry.attach_as(&id, 101, View::Events, original.clone(), 80, 24, Remedy::Command).unwrap();
        rig.registry.attach_as(&id, 102, View::Events, a_device_sink(&next), 80, 24, Remedy::Command).unwrap();
        original.frames.lock().unwrap().clear();
        super::super::devices::take_off(&home, &first).unwrap();
        let typed = rig.registry.input(&id, 102, "/help");
        let former = rig.registry.input(&id, 101, "/help");
        let told = original.has(|frame| matches!(frame, ServerMessage::Attached { role: Role::ReadOnly, .. }));
        let _ = rig.registry.kill(&id, true);
        assert!(typed.is_ok() && former.is_err() && told, "a lowered device retained control or was not told: input={typed:?}, former={former:?}, told={told}");
    }

    #[test]
    fn control_replay_discards_an_overlong_line_across_output_frames() {
        let rig = rig("split-replay-line");
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the session to wait for input");
        session.broadcast_output(&vec![b'x'; SCROLLBACK + 10]);
        session.broadcast_output(b"still in the discarded line");
        let during = Arc::new(Collector::default());
        rig.registry.attach_as(&id, 101, View::Rendered, during.clone(), 80, 24, Remedy::Command).unwrap();
        let partial = during.rendered();
        session.broadcast_output(b"\r\ncomplete line\r\n");
        let after = Arc::new(Collector::default());
        rig.registry.attach_as(&id, 102, View::Rendered, after.clone(), 80, 24, Remedy::Command).unwrap();
        let complete = after.rendered();
        let _ = rig.registry.kill(&id, true);
        assert!(partial.starts_with("Earlier output is not shown here;") && partial.ends_with("session.\r\n"), "a cut line was retained across frames");
        assert!(complete.ends_with("session.\r\ncomplete line\r\n"), "the next whole line was not replayed");
        assert!(complete.len() < 256, "the ring retained an overlong line");
    }

    #[test]
    fn control_handover_replays_the_permission_prompt_after_the_role_frame() {
        let rig = rig("question-on-handover");
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the session to wait for input");
        rig.registry.attach_as(&id, 101, View::Rendered, Arc::new(Collector::default()), 80, 24, Remedy::Command).unwrap();
        let page = Arc::new(Collector::default());
        rig.registry.attach_as(&id, 102, View::Events, page.clone(), 80, 24, Remedy::Command).unwrap();
        let question = a_question(rig.registry.broker().clone(), id.clone());
        wait_for(|| page.has(|frame| matches!(frame, ServerMessage::PermRequest { call_id, .. } if super::super::perm::asked_again_about(call_id, "c1"))), "the page to see the open permission prompt");
        page.frames.lock().unwrap().clear();
        rig.registry.detach_client(&id, 101, CLIENT_LEFT);
        let ordered = {
            let frames = page.frames.lock().unwrap();
            let role = frames.iter().position(|frame| matches!(frame, ServerMessage::Attached { role: Role::Interactive, .. }));
            let prompt = frames.iter().position(|frame| matches!(frame, ServerMessage::PermRequest { call_id, .. } if super::super::perm::asked_again_about(call_id, "c1")));
            role.zip(prompt).is_some_and(|(role, prompt)| role < prompt)
        };
        rig.registry.decide(&id, &rig.registry.broker().question_for_call(&id, "c1"), Answer::Deny, "operator", None, None).unwrap();
        question.join().unwrap();
        let _ = rig.registry.kill(&id, true);
        assert!(ordered, "the page's role frame cleared its prompt without replaying the open question");
    }

    #[test]
    fn control_queries_do_not_send_a_new_attachment_after_the_session_ends() {
        let rig = rig("ended-control-query");
        let page = Arc::new(Collector::default());
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), Some((View::Events, page.clone(), 80, 24)), None).unwrap();
        rig.registry.kill(&id, true).unwrap();
        page.frames.lock().unwrap().clear();
        let _ = rig.registry.interactive_client_id(&id);
        assert!(!page.has(|frame| matches!(frame, ServerMessage::Attached { .. })), "a control query reopened the page after its terminal state frame");
    }

    #[test]
    fn control_passes_to_a_page_when_its_terminal_leaves() {
        let rig = rig("page-handover");
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the session to wait for input");
        let terminal = Arc::new(Collector::default());
        let page = Arc::new(Collector::default());
        assert_eq!(rig.registry.attach_as(&id, 101, View::Rendered, terminal, 80, 24, Remedy::Command).unwrap(), Role::Interactive);
        assert_eq!(rig.registry.attach_as(&id, 102, View::Events, page.clone(), 80, 24, Remedy::Command).unwrap(), Role::ReadOnly);
        rig.registry.detach_client(&id, 101, CLIENT_LEFT);
        let typed = rig.registry.input(&id, 102, "/help");
        let promoted = page.has(|frame| matches!(frame, ServerMessage::Attached { role: Role::Interactive, .. }));
        let _ = rig.registry.kill(&id, true);
        assert!(typed.is_ok() && promoted, "the page could not drive after the terminal left: {typed:?}");
    }

    #[test]
    fn a_watcher_that_cannot_be_asked_is_never_handed_control() {
        struct Watcher(Arc<Collector>);
        impl Sink for Watcher {
            fn send(&self, message: &ServerMessage) { self.0.send(message) }
            fn device(&self) -> Option<String> { None }
            fn asks_a_person(&self) -> bool { false }
        }
        let rig = rig("watcher-handover");
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the session to wait for input");
        let terminal = Arc::new(Collector::default());
        let heard = Arc::new(Collector::default());
        assert_eq!(rig.registry.attach_as(&id, 101, View::Rendered, terminal, 80, 24, Remedy::Command).unwrap(), Role::Interactive);
        assert_eq!(rig.registry.watch_as(&id, 102, View::Events, Arc::new(Watcher(heard.clone())), 80, 24, Remedy::Command).unwrap(), Role::ReadOnly);
        rig.registry.detach_client(&id, 101, CLIENT_LEFT);
        let promoted = heard.has(|frame| matches!(frame, ServerMessage::Attached { role: Role::Interactive, .. }));
        let taken = rig.registry.take_control(&id, 102);
        let page = Arc::new(Collector::default());
        let page_role = rig.registry.attach_as(&id, 103, View::Events, page, 80, 24, Remedy::Command);
        let _ = rig.registry.kill(&id, true);
        assert!(!promoted, "a watcher that no person answers through was handed interactive control when the terminal left");
        assert!(taken.is_err(), "a watcher that no person answers through took control");
        assert_eq!(page_role.unwrap(), Role::Interactive, "a page attaching after the terminal left was not given control");
    }

    #[test]
    fn control_does_not_let_a_removed_device_block_an_approved_page() {
        let rig = rig("read-before-write");
        let home = rig.dir.join("home");
        let observer = paired(&home, "Observer");
        let operator = paired(&home, "Operator");
        super::super::devices::take_off(&home, &observer).unwrap();
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the session to wait for input");
        let read_role = rig.registry.attach_as(&id, 101, View::Events, a_device_sink(&observer), 80, 24, Remedy::Command).unwrap();
        let page = a_device_sink(&operator);
        let write_role = rig.registry.attach_as(&id, 102, View::Events, page.clone(), 80, 24, Remedy::Command).unwrap();
        let mut io = SocketIo::new(session.clone());
        crate::cli::ui::screen::Io::asking(&mut io, true);
        let answered = rig.registry.answer_the_open_question(&id, 102, "/help", false, None);
        crate::cli::ui::screen::Io::asking(&mut io, false);
        let typed = rig.registry.input(&id, 102, "/help");
        let _ = rig.registry.kill(&id, true);
        assert!(typed.is_ok() && answered.is_ok(), "the Read device blocked the Write page: input={typed:?}, answered={}", answered.is_ok());
        assert_eq!(read_role, Role::ReadOnly);
        assert_eq!(write_role, Role::Interactive);
    }

    #[test]
    fn control_replay_names_the_truncation_and_starts_after_a_whole_line() {
        let rig = rig("bounded-replay");
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the session to wait for input");
        let mut output = b"\x1b[31m".to_vec();
        output.extend(std::iter::repeat_n(b'x', SCROLLBACK + 1024));
        output.extend_from_slice(b"\x1b[0m\r\nkept-line\r\n");
        session.broadcast_output(&output);
        let late = Arc::new(Collector::default());
        rig.registry.attach_as(&id, 101, View::Rendered, late.clone(), 80, 24, Remedy::Command).unwrap();
        let replay = late.rendered();
        let _ = rig.registry.kill(&id, true);
        assert!(replay.starts_with("Earlier output is not shown here;"), "replay omitted its truncation notice: {:?}", replay.get(..100));
        assert!(replay.contains(&format!("resolute log {id}")));
        assert!(replay.ends_with("\r\nkept-line\r\n"), "replay was not trimmed at a line boundary");
        assert!(!replay.contains('x') && !replay.contains('\u{1b}'), "replay began within a discarded line or escape");
    }

    #[test]
    fn a_folder_is_matched_without_a_birth_time_when_either_side_has_none() {
        assert!(super::the_same_folder((1, 2, None), (1, 2, Some(5))));
        assert!(super::the_same_folder((1, 2, Some(5)), (1, 2, None)));
        assert!(super::the_same_folder((1, 2, None), (1, 2, None)));
        assert!(!super::the_same_folder((1, 2, Some(5)), (1, 2, Some(6))));
        assert!(!super::the_same_folder((1, 3, None), (1, 2, None)));
    }

    #[test]
    fn simultaneous_daemon_starts_reserve_one_agent_allowance_atomically() {
        let rig = rig("agent-admission");
        let name = format!("gate-starts-{}-{:?}", std::process::id(), std::thread::current().id());
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let workers = (0..2).map(|_| {
            let home = rig.dir.join("home");
            let name = name.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || super::reserve_an_agent_session(&home, &name, 1, &|| { barrier.wait(); }))
        }).collect::<Vec<_>>();
        let outcomes = workers.into_iter().map(|worker| worker.join().unwrap()).collect::<Vec<_>>();
        assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), 1, "two starts consumed one agent allowance: {outcomes:?}");
    }

    #[test]
    fn a_wake_and_a_daemon_start_share_the_same_atomic_agent_allowance() {
        let rig = rig("agent-wake-admission");
        let name = format!("gate-wake-{}-{:?}", std::process::id(), std::thread::current().id());
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let home = rig.dir.join("home");
        let worker_name = name.clone();
        let worker = std::thread::spawn(move || super::reserve_an_agent_session(&home, &worker_name, 1, &|| {
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        }));
        entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let wake = crate::agents::inflight::reserve_under(&rig.dir.join("home"), &name);
        assert_eq!(wake.open_before, 0);
        release_tx.send(()).unwrap();
        let result = worker.join().unwrap();
        assert!(result.is_err(), "a daemon start ignored the wake's reservation: {result:?}");
    }
    #[test]
    fn an_agent_update_wait_does_not_hold_an_unrelated_attach() {
        let rig = rig("pickup-agent-wait");
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let project = rig.dir.join("proj").display().to_string();
        let other = rig.registry.start(&project, None, None).unwrap();
        std::fs::create_dir_all(layout.agents().join("pickup-held")).unwrap();
        let mut saved = crate::session::live::LiveSession::start(&layout, Default::default(), 4096, &project, "test/model", serde_json::Map::new(), Some("pickup-held"), None, None, None).unwrap();
        saved.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        saved.transition(crate::session::state::State::Detached, crate::session::state::Reason::GracePeriodExpired).unwrap();
        let id = saved.id().to_string();drop(saved);
        let guard = crate::agents::index::update_lock(&layout, "pickup-held").unwrap();
        let registry = rig.registry.clone();let resumed = id.clone();
        let waiting = std::thread::spawn(move || registry.resume_asked(&resumed, None, None, &Default::default()));
        wait_for(|| rig.registry.inner.being_prepared.lock().unwrap().1.contains(&id), "the resume to reserve its id before the held index wait");
        let (sent, got) = std::sync::mpsc::channel();
        let registry = rig.registry.clone();let attached = other.clone();
        let unrelated = std::thread::spawn(move || { let _ = sent.send(registry.attach_as(&attached, 83, View::Events, Arc::new(Collector::default()), 80, 24, Remedy::Command)); });
        let prompt = got.recv_timeout(Duration::from_millis(500));
        drop(guard);
        let resumed = waiting.join().unwrap();unrelated.join().unwrap();
        rig.registry.kill(&other, true).unwrap();
        eprintln!("agent_update_wait: unrelated_attach_prompt={}; resumed_after_release={resumed:?}", prompt.as_ref().is_ok_and(|answer| answer.is_ok()));
        assert!(prompt.is_ok_and(|answer| answer.is_ok()), "an agent's index wait held an unrelated attach");
    }

    fn saturate_terminal(stream: &mut std::os::unix::net::UnixStream) {
        use std::io::Write;
        stream.set_nonblocking(true).unwrap();
        let mut full = false;
        for _ in 0..256 {
            match stream.write(&[b'x'; 4096]) {
                Ok(_) => {},
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => { full = true; break; },
                Err(err) => panic!("the terminal fixture could not fill its socket: {err}"),
            }
        }
        stream.set_nonblocking(false).unwrap();
        assert!(full, "the bounded fixture did not make the terminal stop accepting output");
    }

    #[test]
    fn a_watcher_waiting_on_the_pickup_claim_does_not_pick_up_a_session_that_finished_meanwhile() {
        let rig = rig("watch-finished-meanwhile");
        let project = rig.dir.join("proj").display().to_string();
        let id = rig.registry.start(&project, None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the live session");
        let claim = rig.registry.claim_session_pickup(&id);
        let held = claim.lock().unwrap();
        let registry = rig.registry.clone();
        let watched = id.clone();
        let watcher = std::thread::spawn(move || {
            registry.watch_as(&watched, 90, View::Events, Arc::new(Collector::default()), 80, 24, Remedy::Method).map(|_| ())
        });
        std::thread::sleep(Duration::from_millis(150));
        session.finished.store(true, Ordering::SeqCst);
        drop(held);
        let answered = watcher.join().unwrap();
        session.finished.store(false, Ordering::SeqCst);
        let _ = rig.registry.kill(&id, true);
        assert_eq!(
            answered,
            Err(a_watcher_cannot_pick_up(&id)),
            "a watch-only client picked up a session that finished while it waited for the pickup claim"
        );
    }

    #[test]
    fn an_unread_terminal_replay_does_not_hold_status_state_or_another_attach() {
        let rig = rig("unread-terminal-replay");
        let project = rig.dir.join("proj").display().to_string();
        let id = rig.registry.start(&project, None, None).unwrap();
        let other = rig.registry.start(&project, None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the first live session");
        let (mut ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        saturate_terminal(&mut ours);
        let sink = Arc::new(super::super::conn::Writer::new(ours));
        let (attached, reception) = std::sync::mpsc::channel();
        let registry = rig.registry.clone();
        let attached_id = id.clone();
        let first = std::thread::spawn(move || { let result = registry.attach_as(&attached_id, 80, View::Rendered, sink, 80, 24, Remedy::Command); attached.send(result).unwrap(); });
        std::thread::sleep(Duration::from_millis(100));
        let (answers, received) = std::sync::mpsc::channel();
        let mut jobs = Vec::new();
        for case in 0..4 {
            let answers = answers.clone();
            let registry = rig.registry.clone();
            let id = id.clone();
            let other = other.clone();
            let session = session.clone();
            jobs.push(std::thread::spawn(move || {
                let began = Instant::now();
                let okay = match case {
                    0 => registry.status(&id).is_ok(),
                    1 => { session.set_state(crate::session::state::State::Running); true },
                    2 => registry.attach_as(&other, 81, View::Events, Arc::new(Collector::default()), 80, 24, Remedy::Command).is_ok(),
                    _ => registry.attach_as(&id, 84, View::Events, Arc::new(Collector::default()), 80, 24, Remedy::Command).is_ok(),
                };
                let _ = answers.send((case, okay, began.elapsed()));
            }));
        }
        drop(answers);
        let deadline = Instant::now() + Duration::from_millis(750);
        let mut decided = Vec::new();
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match received.recv_timeout(left) { Ok(row) => decided.push(row), Err(_) => break }
            if decided.len() == 4 { break; }
        }
        let replay_done = reception.try_recv().is_ok();
        theirs.shutdown(std::net::Shutdown::Both).unwrap();
        first.join().unwrap();
        for job in jobs { job.join().unwrap(); }
        rig.registry.kill(&id, true).unwrap();
        rig.registry.kill(&other, true).unwrap();
        eprintln!("unread_terminal_replay: replay_done={replay_done}; status/state/other_attach/same_attach within750ms={decided:?}");
        assert_eq!(decided.len(), 4, "one terminal held status, a state change or an unrelated attach");
        assert!(decided.iter().all(|(_, okay, took)| *okay && *took < Duration::from_millis(750)));
        assert!(replay_done, "the unread terminal held the attachment itself");
    }

    #[test]
    fn an_unread_terminal_state_broadcast_releases_the_state_lock() {
        let rig = rig("unread-terminal-state");
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the live session");
        let (mut ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        saturate_terminal(&mut ours);
        session.clients.lock().unwrap().push(Arc::new(Client {
            id: 82, view: View::Events, role: Mutex::new(Role::ReadOnly),
            sink: Arc::new(super::super::conn::Writer::new(ours)),
            told_it_cannot_type: AtomicBool::new(false), control_taken: AtomicBool::new(false), permissions_replayed: Mutex::new(Default::default()),
        }));
        let (done, received) = std::sync::mpsc::channel();
        let held = session.clone();
        let worker = std::thread::spawn(move || { held.set_state(crate::session::state::State::Running); let _ = done.send(()); });
        std::thread::sleep(Duration::from_millis(100));
        let (status, answer) = std::sync::mpsc::channel();
        let registry = rig.registry.clone();
        let asked = id.clone();
        let reader = std::thread::spawn(move || { let _ = status.send(registry.status(&asked)); });
        let changed = received.recv_timeout(Duration::from_millis(500)).is_ok();
        let readable = answer.recv_timeout(Duration::from_millis(500)).is_ok();
        theirs.shutdown(std::net::Shutdown::Both).unwrap();
        worker.join().unwrap();reader.join().unwrap();
        rig.registry.kill(&id, true).unwrap();
        eprintln!("unread_terminal_state: changed={changed}; status_readable={readable}");
        assert!(changed && readable, "a socket write held the session state lock");
    }

    use super::*;

    #[test]
    fn a_run_that_answered_after_an_unreached_turn_reads_as_neither_failed_nor_unreached() {
        let last = LastTurn::default();
        last.hold_outcome(true, true);
        assert_eq!(last.failed_and_unreached(), (true, true));
        last.settle(true);
        assert_eq!(last.failed_and_unreached(), (true, true), "a run that did not answer lost why its last turn failed");
        last.hold_outcome(true, true);
        last.settle(false);
        assert_eq!(
            last.failed_and_unreached(),
            (false, false),
            "a run that answered still reads as a backend that was not reached, so `resolute run` exits as a network failure"
        );
    }

    #[test]
    fn a_session_completion_notice_lands_a_held_agent_update() {
        use crate::agents::{index, lifecycle::{State, Trigger}};
        let rig = rig("update-notice");
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let dir = layout.agents().join("update-notice");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("resolute.toml"), "[agent]\nname = \"update-notice\"\nversion = \"1.0.0\"\nsummary = \"Check notices\"\nlicense = \"MIT\"\n[identity]\nrole = \"researcher\"\npersona = \"Check sources\"\n[runtime]\nmodel = \"test/model\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n").unwrap();
        index::activate(&layout, "update-notice", crate::storage::perms::Policy::default()).unwrap();
        index::apply(&layout, "update-notice", Trigger::Update, crate::storage::perms::Policy::default()).unwrap();
        rig.registry.sessions_changed();
        wait_for(|| index::state_of(&layout, "update-notice") == Ok(State::Active), "the held update to land after its last session completes");
    }

    #[test]
    fn a_resume_uses_its_recorded_project_when_the_command_is_typed_at_home() {
        let rig = rig("resume-project-location");
        std::fs::write(rig.dir.join("home/config.toml"), "sandbox = true\n").unwrap();
        let (id, old) = finished_detached(&rig);
        drop(old);
        let resumed = rig.registry.start_or_resume(&rig.dir.display().to_string(), Some(&id), None, None, None, None);
        assert!(resumed.is_ok(), "a resume in its recorded project was judged by the command's home folder: {resumed:?}");
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        assert_eq!(crate::session::Meta::read(&layout, &id).unwrap().project_path, rig.dir.join("proj").display().to_string());
        rig.registry.kill(&id, true).unwrap();
    }

    #[test]
    fn terminal_sessions_refuse_composed_interactive_and_key_input() {
        let mut failures = Vec::new();
        for state in [crate::session::state::State::Completed, crate::session::state::State::Failed, crate::session::state::State::Killed] {
            let rig = rig(&format!("terminal-input-{}", state.as_str()));
            let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
            let session = rig.registry.get(&id).unwrap();
            wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the live input control");
            session.set_state(state);
            let before = session.input.lock().unwrap_or_else(|e| e.into_inner()).queue.len();
            for result in [rig.registry.input_the_daemon_composed(&id, "late composed input"), rig.registry.input(&id, 0, "late interactive input"), rig.registry.keys(&id, 0, b"late keys") ] {
                if !result.as_ref().is_err_and(|why| why.contains("has ended") && why.contains("new")) { failures.push(format!("{}: {result:?}", state.as_str())); }
            }
            let after = session.input.lock().unwrap_or_else(|e| e.into_inner()).queue.len();
            if before != after { failures.push(format!("{} queued input after its end", state.as_str())); }
            rig.registry.kill(&id, true).unwrap();
        }
        assert!(failures.is_empty(), "terminal input admitted: {failures:?}");
    }

    #[test]
    fn a_detached_snapshot_on_disk_has_no_live_question_or_permission() {
        let rig = rig("detached-status");
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let id = crate::session::live::new_id();
        std::fs::create_dir_all(layout.session(&id)).unwrap();
        let mut row = json!({"model":"kept-model", "tokens":23, "clients":4});
        for field in ["worker_running", "waiting_permission", "waiting_on_question", "asking", "input_waiting", "pending_confirm", "answer_is_secret"] {
            row[field] = json!(true);
        }
        for field in ["pending_call_id", "pending_tool", "pending_kind", "pending_facts", "question"] {
            row[field] = json!("unanswered");
        }
        keep_detached_status(&layout, &id, row).unwrap();
        let kept: Value = serde_json::from_slice(&std::fs::read(layout.session(&id).join("daemon_state.json")).unwrap()).unwrap();
        assert_eq!(kept["model"], "kept-model");
        assert_eq!(kept["tokens"], 23);
        assert_eq!(kept["clients"], 0);
        for field in ["worker_running", "waiting_permission", "waiting_on_question", "asking", "input_waiting", "pending_confirm", "answer_is_secret"] {
            assert_eq!(kept[field], false, "live {field} persisted: {kept}");
        }
        for field in ["pending_call_id", "pending_tool", "pending_kind", "pending_facts", "question"] {
            assert!(kept[field].is_null(), "live {field} persisted: {kept}");
        }
        eprintln!("detached status: seven live flags and five pending fields scrubbed on disk; model and token controls kept");
    }

    #[test]
    fn attaching_does_not_restart_an_agent_while_its_update_is_held() {
        use crate::agents::{index, lifecycle::Trigger};
        let rig = rig("update-attach");
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let policy = crate::storage::perms::Policy::default();
        index::activate(&layout, "attach-held", policy).unwrap();
        index::apply(&layout, "attach-held", Trigger::Update, policy).unwrap();
        let mut session = crate::session::live::LiveSession::start(&layout, policy, 4096, &rig.dir.join("proj").display().to_string(), "test/model", serde_json::Map::new(), Some("attach-held"), None, None, None).unwrap();
        session.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        session.transition(crate::session::state::State::Detached, crate::session::state::Reason::GracePeriodExpired).unwrap();
        let id = session.id().to_string();
        drop(session);
        let before = std::fs::read(layout.session_events(&id)).unwrap();
        let why = rig.registry.attach(&id, View::Rendered, Arc::new(Collector::default()), 80, 24).expect_err("a held update admitted a session");
        assert!(why.contains("update held or running"), "{why}");
        assert_eq!(std::fs::read(layout.session_events(&id)).unwrap(), before);
    }

    #[derive(Default)]
    struct Collector {
        frames: Mutex<Vec<ServerMessage>>,
        device: Option<String>,
        not_a_person: bool,
        page: bool,
        piped: bool,
    }

    impl Sink for Collector {
        fn tty(&self) -> crate::cli::ui::term::Tty {
            if self.piped { crate::cli::ui::term::Tty::Piped } else { crate::cli::ui::term::Tty::Interactive }
        }

        fn is_a_page(&self) -> bool {
            self.page
        }

        fn send(&self, message: &ServerMessage) {
            self.frames
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(message.clone());
        }

        fn device(&self) -> Option<String> {
            self.device.clone()
        }

        fn asks_a_person(&self) -> bool {
            !self.not_a_person
        }
    }

    impl Collector {
        fn rendered(&self) -> String {
            let frames = self.frames.lock().unwrap_or_else(|e| e.into_inner());
            let mut out = Vec::new();
            for frame in frames.iter() {
                if let ServerMessage::Output { bytes, .. } = frame {
                    out.extend_from_slice(bytes);
                }
            }
            String::from_utf8_lossy(&out).to_string()
        }

        fn has<F: Fn(&ServerMessage) -> bool>(&self, predicate: F) -> bool {
            self.frames
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .any(predicate)
        }
    }

    struct Rig {
        dir: std::path::PathBuf,
        registry: Registry,
    }

    fn finished_detached(rig: &Rig) -> (String, Arc<Session>) {
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the session to wait without a task");
        rig.registry.detach_remaining();
        wait_for(|| session.finished.load(Ordering::SeqCst), "the detached worker to finish");
        assert_eq!(session.state(), crate::session::state::State::Detached);
        (id, session)
    }

    fn tear_the_last_line(layout: &crate::storage::Layout, id: &str) {
        use std::io::Write;
        let mut log = std::fs::OpenOptions::new().append(true).open(layout.session_events(id)).unwrap();
        log.write_all(b"{\"seq\":9999,\"type\":\"tool_ca").unwrap();
    }

    #[test]
    fn a_session_whose_log_ends_in_a_torn_line_is_still_resumed_and_recovered() {
        let first = rig("torn-tail-resume");
        let layout = crate::storage::Layout::at(first.dir.join("home"));
        let (id, session) = finished_detached(&first);
        first.registry.inner.sessions.lock().unwrap().remove(&id);
        drop(session);
        tear_the_last_line(&layout, &id);
        assert_eq!(first.registry.resume_asked(&id, None, None, &Default::default()).ok(), Some(id.clone()), "a crash that tore the log's last line made the session unknown to resume");
        first.registry.end(&id).unwrap();

        let second = rig("torn-tail-recovery");
        let layout = crate::storage::Layout::at(second.dir.join("home"));
        let mut running = crate::session::live::LiveSession::start(&layout, crate::storage::perms::Policy::default(), 4096, &second.dir.join("proj").display().to_string(), "test/model", serde_json::Map::new(), None, None, None, None).unwrap();
        running.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        let id = running.id().to_string();
        drop(running);
        tear_the_last_line(&layout, &id);
        assert!(second.registry.recover_crashed().iter().any(|recovered| recovered.id == id), "a crash that tore the log's last line hid the session from crash recovery");
    }

    #[test]
    fn resume_and_attach_restore_an_evicted_detached_session_from_disk() {
        for route in ["resume", "attach"] {
            let rig = rig(&format!("disk-pickup-{route}"));
            let (id, session) = finished_detached(&rig);
            rig.registry.inner.sessions.lock().unwrap().remove(&id);
            assert!(rig.registry.get(&id).is_none());
            let weak = Arc::downgrade(&session);
            drop(session);
            wait_for(|| weak.upgrade().is_none(), "the original live session to release its memory");
            let collector = Arc::new(Collector::default());
            match route {
                "resume" => assert_eq!(rig.registry.resume_asked(&id, None, Some((View::Rendered, collector.clone(), 80, 24)), &crate::daemon::protocol::Asked::default()).unwrap(), id),
                _ => assert_eq!(rig.registry.attach_as(&id, rig.registry.next_client_id(), View::Rendered, collector.clone(), 80, 24, Remedy::Command).unwrap(), Role::Interactive),
            }
            wait_for(|| collector.rendered().contains("RESOLUTE"), "the resumed header");
            let picked = rig.registry.get(&id).unwrap();
            assert!(!picked.finished.load(Ordering::SeqCst));
            assert_eq!(picked.project_path, rig.dir.join("proj").display().to_string());
            assert_eq!(rig.registry.detached_count(), 0);
            rig.registry.end(&id).unwrap();
            eprintln!("{route}: original live allocation freed; same session restored from disk with a live worker");
        }
    }

    #[test]
    fn a_finished_detached_session_releases_live_memory_and_remains_listed() {
        let rig = rig("detached-memory");
        let (id, session) = finished_detached(&rig);
        let weak = Arc::downgrade(&session);
        drop(session);
        wait_for(|| weak.upgrade().is_none(), "the detached live state to be evicted");
        assert!(rig.registry.get(&id).is_none());
        let rows = rig.registry.list();
        let row = rows.iter().find(|row| row["session_id"] == id).expect("the detached session disappeared from the listing");
        assert_eq!(row["state"], "detached");
        assert_eq!(row["worker_running"], false);
        assert_eq!(row["clients"], 0);
        assert_eq!(rig.registry.detached_count(), 1);
        assert!(crate::session::Meta::read(&crate::storage::Layout::at(rig.dir.join("home")), &id).is_some());
        let status = rig.registry.status(&id).expect("the page and Status must still find the detached session");
        assert_eq!(status["state"], "detached");
        assert_eq!(status["worker_running"], false);
        for field in ["turn_failed", "backend_unreached", "model_error", "modes", "tool_list", "tokens", "gates"] {
            assert!(status.get(field).is_some(), "detached status lost {field}: {status}");
        }
        assert_eq!(rig.registry.state_and_last_turn(&id), Some(("detached".to_string(), status["turn_failed"].as_bool().unwrap())));
        assert!(rig.registry.require_live(&id).unwrap_err().contains(&format!("resolute attach {id}")));
        assert!(rig.registry.revoke_grant(&id, "g_1", "operator").unwrap_err().contains("detached"));
        eprintln!("detached: live state freed; listing and disk history kept");
    }

    #[test]
    fn a_session_whose_project_folder_was_renamed_is_still_on_its_board() {
        let rig = rig("renamed-project");
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        std::fs::rename(rig.dir.join("proj"), rig.dir.join("renamed")).unwrap();
        let root = std::fs::canonicalize(rig.dir.join("renamed")).unwrap();
        let live = rig.registry.project_live(&root);
        let _ = rig.registry.end(&id);
        assert!(live.iter().any(|session| session.session_id == id), "a session whose project folder was renamed dropped off the folder's board while it still runs");
    }

    #[test]
    fn a_live_session_in_an_unlisted_folder_holding_a_project_is_counted_when_its_meta_is_missing_or_says_it_ended() {
        let rig = rig("holding-live");
        let home = rig.dir.join("home");
        let layout = crate::storage::Layout::at(&home);
        let outer = rig.dir.join("proj");
        let inner = outer.join("inner");
        let beside = rig.dir.join("beside");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::create_dir_all(&beside).unwrap();
        let id = rig.registry.start(&outer.display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the live session");
        let on_disk = crate::projects::identity::sessions_open_on_disk(&home);
        let with_its_meta = rig.registry.sessions_open_at_or_around(&inner);
        let beside_it = rig.registry.sessions_open_at_or_around(&beside);
        let meta = layout.session_meta(&id);
        let kept = std::fs::read_to_string(&meta).unwrap();
        std::fs::remove_file(&meta).unwrap();
        let disk_without_meta = on_disk(&inner);
        let without_meta = rig.registry.sessions_open_at_or_around(&inner);
        let mut ended: serde_json::Value = serde_json::from_str(&kept).unwrap();
        ended["state"] = serde_json::json!(crate::session::state::State::Killed.as_str());
        std::fs::write(&meta, ended.to_string()).unwrap();
        let disk_said_ended = on_disk(&inner);
        let said_ended = rig.registry.sessions_open_at_or_around(&inner);
        std::fs::write(&meta, &kept).unwrap();
        rig.registry.kill(&id, true).unwrap();
        let after_the_kill = rig.registry.sessions_open_at_or_around(&inner);
        assert_eq!(with_its_meta, vec![id.clone()], "control: a live session in the folder holding the project is not counted with its meta in place");
        assert!(beside_it.is_empty(), "control: a session in another folder is counted for a folder beside it: {beside_it:?}");
        assert!(disk_without_meta.is_empty() && disk_said_ended.is_empty(), "control: the disk still sees the session, so this row does not measure the live registry: {disk_without_meta:?} {disk_said_ended:?}");
        assert_eq!(without_meta, vec![id.clone()], "a live session in an unlisted folder holding the project went uncounted once its meta was missing");
        assert_eq!(said_ended, vec![id.clone()], "a live session in an unlisted folder holding the project went uncounted once its meta said it ended");
        assert!(after_the_kill.is_empty(), "a killed session is still counted: {after_the_kill:?}");
    }

    #[test]
    fn a_session_beneath_a_project_stops_its_close_and_one_in_a_folder_holding_it_does_not() {
        let rig = rig("close-beneath-only");
        let home = rig.dir.join("home");
        let outer = rig.dir.join("proj");
        let inner = outer.join("inner");
        std::fs::create_dir_all(inner.join("sub")).unwrap();
        let inner = inner.canonicalize().unwrap();
        crate::projects::identity::listed_as(&home, &inner).unwrap();
        let holding = rig.registry.start(&outer.display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&holding).unwrap();
        wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the live session in the holding folder");
        let open_beneath = |root: &std::path::Path| rig.registry.sessions_open_at_or_beneath(root);
        let open_around = |root: &std::path::Path| rig.registry.sessions_open_at_or_around(root);
        let counted_around = open_around(&inner);
        let closed_under_the_holder = crate::projects::close_project(&home, &inner, &open_beneath);
        crate::projects::reopen_project(&home, &inner).unwrap();
        let beneath = rig.registry.start(&inner.join("sub").display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&beneath).unwrap();
        wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the live session beneath the project");
        let closed_over_one_beneath = crate::projects::close_project(&home, &inner, &open_beneath);
        rig.registry.kill(&beneath, true).unwrap();
        rig.registry.kill(&holding, true).unwrap();
        assert_eq!(counted_around, vec![holding.clone()], "the control failed: the session in the holding folder is not counted around the project");
        assert_eq!(closed_under_the_holder, Ok(true), "a session in a folder holding the project stopped its close, which changes nothing that session uses");
        assert!(closed_over_one_beneath.as_ref().is_err_and(|why| why.contains(&beneath) && why.contains("in it or in a folder inside it") && !why.contains("holds it")), "a session beneath the project did not stop its close, or the refusal names holders it does not count: {closed_over_one_beneath:?}");
    }

    #[test]
    fn a_session_left_open_on_disk_by_a_crash_in_a_folder_holding_a_project_is_counted_and_resolute_kill_clears_it() {
        let rig = rig("holding-crashed");
        let home = rig.dir.join("home");
        let layout = crate::storage::Layout::at(&home);
        let outer = rig.dir.join("proj");
        let inner = outer.join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        let mut crashed = crate::session::live::LiveSession::start(&layout, Default::default(), 4096, &outer.display().to_string(), "test/model", serde_json::Map::new(), None, None, None, None).unwrap();
        crashed.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        let id = crashed.id().to_string();
        drop(crashed);
        let left_open = crate::session::Meta::read(&layout, &id).map(|meta| meta.state);
        let in_the_registry = rig.registry.get(&id).is_some();
        let counted = rig.registry.sessions_open_at_or_around(&inner);
        let killed = rig.registry.kill(&id, false);
        let after_the_kill = rig.registry.sessions_open_at_or_around(&inner);
        let recorded = crate::session::Meta::read(&layout, &id).map(|meta| meta.state);
        assert!(left_open.is_some_and(|state| !state.is_terminal()) && !in_the_registry, "control: the crashed session is not left open on disk only: {left_open:?}, in the registry {in_the_registry}");
        assert_eq!(counted, vec![id.clone()], "a session a crash left open in a folder holding the project is not counted");
        assert!(killed.is_ok(), "`resolute kill`, the remedy every refusal names, did not end the session a crash left open: {killed:?}");
        assert!(recorded.is_some_and(|state| state.is_terminal()), "the kill left the session recorded as open: {recorded:?}");
        assert!(after_the_kill.is_empty(), "the session a crash left open still blocks the project after `resolute kill`: {after_the_kill:?}");
    }

    #[test]
    fn restart_admission_and_the_final_scan_are_one_step() {
        use std::sync::mpsc;
        let rig = rig("restart-admission-race");
        let registry = rig.registry.clone();
        let (scanning, scanned) = mpsc::channel();
        let (finish, finished) = mpsc::channel();
        let scan = std::thread::spawn(move || registry.hold_for_restart(|| {
            scanning.send(()).unwrap();
            finished.recv().unwrap();
            true
        }, |clear| *clear));
        scanned.recv_timeout(Duration::from_secs(5)).unwrap();
        let registry = rig.registry.clone();
        let project = rig.dir.join("proj").display().to_string();
        let (starting, started) = mpsc::channel();
        let (answer, answered) = mpsc::channel();
        let entrant = std::thread::spawn(move || {
            starting.send(()).unwrap();
            answer.send(registry.start(&project, None, None)).unwrap();
        });
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(answered.recv_timeout(Duration::from_millis(100)).is_err());
        finish.send(()).unwrap();
        assert!(scan.join().unwrap().unwrap());
        let held = rig.dir.join("home/restart-held");
        wait_for(|| std::fs::read_dir(&held).is_ok_and(|entries| entries.count() == 1), "the durable held start");
        assert!(rig.registry.inner.sessions.lock().unwrap().is_empty());
        assert!(answered.recv_timeout(Duration::from_millis(100)).is_err(), "a start slipped between the final scan and stop");
        rig.registry.release_restart_hold();
        let id = answered.recv_timeout(Duration::from_secs(10)).unwrap().unwrap();
        entrant.join().unwrap();
        assert_eq!(std::fs::read_dir(held).unwrap().count(), 0);
        rig.registry.end(&id).unwrap();
        eprintln!("A concurrent start remained durable and unprepared across the final scan; release admitted it without refusal.");
    }

    #[test]
    fn restart_admission_waits_for_preparation_before_scanning() {
        use std::sync::mpsc;
        let rig = rig("restart-preparation");
        let (entered, entering) = mpsc::channel();
        let release = Arc::new(std::sync::Barrier::new(2));
        *rig.registry.inner.before_preparation.lock().unwrap() = Some(Arc::new({
            let release = release.clone();
            move |_| { entered.send(()).unwrap(); release.wait(); }
        }));
        let registry = rig.registry.clone();
        let project = rig.dir.join("proj").display().to_string();
        let start = std::thread::spawn(move || registry.start(&project, None, None));
        entering.recv_timeout(Duration::from_secs(5)).unwrap();
        let scanned = AtomicBool::new(false);
        let held = rig.registry.hold_for_restart(|| { scanned.store(true, Ordering::SeqCst); true }, |clear| *clear);
        release.wait();
        let id = start.join().unwrap().unwrap();
        assert!(held.is_err());
        assert!(!scanned.load(Ordering::SeqCst), "the scan ran while preparation had not written its running state");
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn restart_admission_holds_page_input_without_losing_its_identity() {
        use std::sync::mpsc;
        let (rig, id, session, _, _) = a_page_driving_a_session_a_terminal_watches("restart-page-input");
        assert!(rig.registry.hold_for_restart(|| true, |clear| *clear).unwrap());
        let registry = rig.registry.clone();
        let session_id = id.clone();
        let (answer, answered) = mpsc::channel();
        let input = std::thread::spawn(move || answer.send(registry.input_identified(&session_id, registry.first_client_id(&session_id).unwrap(), "/status", Some("held-input"))).unwrap());
        let folder = rig.dir.join("home/restart-held");
        wait_for(|| std::fs::read_dir(&folder).is_ok_and(|entries| entries.count() == 1), "the held page input");
        let path = std::fs::read_dir(&folder).unwrap().next().unwrap().unwrap().path();
        let saved = HeldRequest::from_json(serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap()).unwrap();
        assert!(matches!(saved, HeldRequest::Input { input_id: Some(ref id), ref text, .. } if id == "held-input" && text == "/status"));
        assert!(answered.recv_timeout(Duration::from_millis(100)).is_err());
        assert!(session.input.lock().unwrap().queue.is_empty());
        rig.registry.release_restart_hold();
        answered.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        input.join().unwrap();
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 0);
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn restart_admission_keeps_an_oversized_request_for_repair_without_starting_it() {
        let rig = rig("restart-bounded-request");
        let path = rig.registry.store_restart_request(&HeldRequest::Start {
            project: rig.dir.join("proj").display().to_string(), resume: None, model: None,
            asked: crate::daemon::protocol::Asked::default(), first_task: None, task: None, principal: None,
        }).unwrap();
        let before = std::fs::read(&path).unwrap();
        {
            let _budget = crate::storage::atomic::record_file_test_budget(1);
            rig.registry.replay_restart_requests();
        }
        assert_eq!(std::fs::read(&path).unwrap(), before, "an oversized request must remain intact for repair");
        assert!(rig.registry.inner.sessions.lock().unwrap().is_empty(), "a request past the reader budget started a session");
        rig.registry.replay_restart_requests();
        assert!(!path.exists(), "a request within the normal budget was not replayed");
        let ids: Vec<String> = rig.registry.inner.sessions.lock().unwrap().keys().cloned().collect();
        assert_eq!(ids.len(), 1);
        rig.registry.end(&ids[0]).unwrap();
    }

    #[test]
    fn restart_admission_validates_its_directory_without_following_a_link_or_hiding_an_error() {
        use std::os::unix::fs::PermissionsExt;
        let rig = rig("restart-checked-directory");
        let folder = rig.dir.join("held");
        Registry::prepare_restart_requests_directory(&folder).unwrap();
        Registry::prepare_restart_requests_directory(&folder).unwrap();
        let link = rig.dir.join("held-link");
        std::os::unix::fs::symlink(&folder, &link).unwrap();
        assert!(Registry::prepare_restart_requests_directory(&link).unwrap_err().contains("symbolic link"));
        let file = rig.dir.join("held-file");
        std::fs::write(&file, "preserve this").unwrap();
        assert!(Registry::prepare_restart_requests_directory(&file).unwrap_err().contains("not a directory"));
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o000)).unwrap();
        let refusal = Registry::prepare_restart_requests_directory(&folder);
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(refusal.unwrap_err().contains("cannot be listed"), "an unreadable directory was mistaken for an absent one");
        assert_eq!(std::fs::read_to_string(file).unwrap(), "preserve this");
    }

    #[test]
    fn restart_admission_refuses_old_waiter_after_replacement_consumes_request() {
        let rig = rig("restart-replacement-consumed-request");
        rig.registry.hold_for_restart(|| (), |()| true).unwrap();
        let old = rig.registry.clone();
        let project = rig.dir.join("proj").display().to_string();
        let waiter = std::thread::spawn(move || {
            old.admit_request(Some(HeldRequest::Start {
                project,
                resume: None,
                model: None,
                asked: Default::default(),
                first_task: None,
                task: Some("/status".into()),
                principal: None,
            })).map(drop)
        });
        wait_for(|| {
            std::fs::read_dir(rig.registry.home().join("restart-held")).into_iter().flatten()
                .filter_map(Result::ok).any(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        }, "the old waiter to store its request");

        let replacement = Registry::new(rig.registry.home(), Broker::new());
        replacement.replay_restart_requests();
        let ids: Vec<_> = replacement.inner.sessions.lock().unwrap().keys().cloned().collect();
        assert_eq!(ids.len(), 1, "the replacement must replay the held start");
        let replayed = replacement.get(&ids[0]).unwrap();
        wait_for(|| replayed.input.lock().unwrap().consumed > 0, "the replacement to run the held task");
        assert_eq!(std::fs::read_dir(rig.registry.home().join("restart-held")).unwrap().count(), 0);

        rig.registry.release_restart_hold();
        let admission = waiter.join().unwrap();
        replacement.end(&ids[0]).unwrap();
        wait_for(|| replayed.finished.load(Ordering::SeqCst), "the replacement worker to end");
        let refusal = admission.expect_err("the old daemon readmitted the request already consumed by the replacement");
        assert!(refusal.contains("the saved copy is no longer present"), "{refusal}");
    }

    #[test]
    fn restart_admission_replays_a_durable_start_in_the_new_registry() {
        let rig = rig("restart-durable-start");
        let path = rig.registry.store_restart_request(&HeldRequest::Start {
            project: rig.dir.join("proj").display().to_string(), resume: None, model: None, asked: crate::daemon::protocol::Asked::default(), first_task: None, task: Some("/status".into()), principal: None,
        }).unwrap();
        let next = Registry::new(rig.dir.join("home"), Broker::new());
        next.replay_restart_requests();
        wait_for(|| !path.exists(), "the new registry to accept the held request");
        let ids: Vec<String> = next.inner.sessions.lock().unwrap().keys().cloned().collect();
        assert_eq!(ids.len(), 1);
        let session = next.get(&ids[0]).unwrap();
        wait_for(|| session.input.lock().unwrap().consumed > 0, "the saved first input to be consumed");
        next.end(&ids[0]).unwrap();
    }

    #[test]
    fn a_held_resume_uses_the_original_session_project() {
        let (rig, id, session, _, _) = a_page_driving_a_session_a_terminal_watches("restart-resume-project");
        let layout = crate::storage::Layout::at(rig.registry.home());
        let recorded_project = crate::session::Meta::read(&layout, &id).unwrap().project_path;
        assert!(std::fs::read_dir(&recorded_project).is_ok(), "the recorded project folder was not there to resume into");
        let stale_project = rig.dir.join("missing-project");
        assert!(!stale_project.exists());
        let path = rig.registry.store_restart_request(&HeldRequest::Start {
            project: stale_project.display().to_string(),
            resume: Some(id.clone()),
            model: None,
            asked: crate::daemon::protocol::Asked::default(),
            first_task: None,
            task: Some("/status".into()),
            principal: None,
        }).unwrap();
        rig.registry.notify_shutdown();
        rig.registry.detach_remaining();
        wait_for(|| session.finished.load(Ordering::SeqCst), "the old session worker to detach");

        let next = Registry::new(rig.registry.home(), Broker::new());
        next.replay_restart_requests();
        assert!(!path.exists(), "held resume refused the current session because the request carried a stale project");
        let resumed = next.get(&id).unwrap();
        wait_for(|| resumed.input.lock().unwrap().consumed > 0, "the original session to consume its held task");
        assert_eq!(next.inner.sessions.lock().unwrap().len(), 1);
        assert_eq!(crate::session::Meta::read(&layout, &id).unwrap().project_path, recorded_project);
        next.end(&id).unwrap();
    }

    #[test]
    fn restart_admission_replays_page_input_after_shutdown_detaches_its_session() {
        let (rig, id, session, _, _) = a_page_driving_a_session_a_terminal_watches("restart-replayed-input");
        let path = rig.registry.store_restart_request(&HeldRequest::Input { session: id.clone(), text: "/status".into(), input_id: Some("held-page-input".into()), principal: None }).unwrap();
        rig.registry.notify_shutdown();
        rig.registry.detach_remaining();
        wait_for(|| session.finished.load(Ordering::SeqCst), "the old session worker to detach");
        let next = Registry::new(rig.dir.join("home"), Broker::new());
        next.replay_restart_requests();
        wait_for(|| !path.exists(), "the restarted daemon to admit the saved page input");
        let resumed = next.get(&id).unwrap();
        wait_for(|| resumed.input.lock().unwrap().consumed > 0, "the resumed session to consume the held input");
        next.end(&id).unwrap();
    }

    #[test]
    fn restart_admission_expires_old_input_and_tells_the_next_page() {
        let (rig, id, session, _, _) = a_page_driving_a_session_a_terminal_watches("restart-old-input");
        let request = || HeldRequest::Input { session: id.clone(), text: "/status".into(), input_id: Some("old-page-input".into()), principal: None };
        let original = rig.registry.store_restart_request(&request()).unwrap();
        let old = original.parent().unwrap().join(format!("{:039}-old.json", 1));
        std::fs::rename(&original, &old).unwrap();
        let fresh = rig.registry.store_restart_request(&HeldRequest::Input { session: id.clone(), text: "/status".into(), input_id: Some("fresh-page-input".into()), principal: None }).unwrap();
        rig.registry.notify_shutdown();
        rig.registry.detach_remaining();
        wait_for(|| session.finished.load(Ordering::SeqCst), "the old session to detach");
        let next = Registry::new(rig.dir.join("home"), Broker::new());
        next.replay_restart_requests();
        wait_for(|| !fresh.exists(), "the fresh held input to run");
        let resumed = next.get(&id).unwrap();
        wait_for(|| resumed.input.lock().unwrap().consumed > 0, "the fresh input to be consumed");
        let warnings = next.warnings_now();
        let consumed = resumed.input.lock().unwrap().consumed;
        next.end(&id).unwrap();
        assert!(old.parent().unwrap().join("expired/000000000000000000000000000000000000001-old.json").exists(), "old input was replayed rather than moved aside");
        assert!(warnings.iter().any(|said| said.contains("1 request") && said.contains("not run") && said.contains("expired") && said.contains("seconds")), "the next page is not told what expired and where: {warnings:?}");
        assert_eq!(consumed, 8, "old input ran as well as fresh input");
    }

    #[test]
    fn restart_admission_never_records_expired_cron_or_runs_unknown_time_requests() {
        let rig = rig("restart-expired-cron");
        let folder = rig.dir.join("home/restart-held");
        let original = rig.registry.store_restart_request(&HeldRequest::AgentCron { agent: "absent-agent".into(), cwd: rig.dir.join("proj"), expression: "* * * * *".into(), at: "old-firing".into() }).unwrap();
        let old = folder.join(format!("{:039}-cron.json", 1));
        std::fs::rename(original, &old).unwrap();
        for name in ["unknown-input.json", "999999999999999999999999999999999999999-input.json"] {
            std::fs::write(folder.join(name), b"unreadable request").unwrap();
        }
        rig.registry.replay_restart_requests();
        let ledger = crate::agents::index::get(&crate::storage::Layout::at(rig.registry.home()), "absent-agent").unwrap();
        assert!(ledger.last_cron_fire.is_none(), "an expired cron request was recorded as fired");
        let expired = folder.join("expired");
        assert_eq!(std::fs::read_dir(&expired).unwrap().count(), 3, "a stale/invalid/future request was not set aside before parsing or recording a firing");
        assert!(rig.registry.warnings_now().iter().any(|said| said.contains("3 requests") && said.contains("not run")));
        rig.registry.replay_restart_requests();
        assert_eq!(std::fs::read_dir(expired).unwrap().count(), 3, "a later replay consumed expired requests");
        assert!(rig.registry.inner.sessions.lock().unwrap().is_empty());
    }

    #[test]
    fn an_expired_held_request_is_removed_once_it_has_been_set_aside_for_its_retention() {
        let rig = rig("restart-expired-retention");
        let folder = rig.dir.join("home/restart-held/expired");
        std::fs::create_dir_all(&folder).unwrap();
        let typed = folder.join(format!("{:039}-typed.json", 1));
        std::fs::write(&typed, b"a chat line typed before the restart").unwrap();
        let now = std::time::SystemTime::now();
        rig.registry.forget_old_expired_requests(now);
        assert!(typed.exists(), "the control failed: a request set aside just now was removed");
        rig.registry.forget_old_expired_requests(now + EXPIRED_HELD_KEPT - Duration::from_secs(60));
        assert!(typed.exists(), "a request was removed before its retention ended");
        rig.registry.forget_old_expired_requests(now + EXPIRED_HELD_KEPT + Duration::from_secs(60));
        assert!(!typed.exists(), "an expired held request with its typed text was kept past its retention");
    }

    #[test]
    fn restart_admission_replays_only_requests_younger_than_ten_minutes() {
        let rig = rig("restart-replay-deadline");
        let folder = rig.dir.join("home/restart-held");
        std::fs::create_dir_all(&folder).unwrap();
        let now = std::time::UNIX_EPOCH + Duration::from_secs(1200);
        let fresh = folder.join(format!("{:039}-fresh.json", Duration::from_secs(600).as_nanos() + 1));
        let expired = folder.join(format!("{:039}-expired.json", Duration::from_secs(600).as_nanos()));
        let future = folder.join(format!("{:039}-future.json", Duration::from_secs(1200).as_nanos() + 1));
        for path in [&fresh, &expired, &future] { std::fs::write(path, b"held").unwrap(); }
        assert_eq!(rig.registry.fresh_restart_requests(vec![fresh.clone(), expired.clone(), future.clone()], now), vec![fresh.clone()]);
        assert!(fresh.exists());
        assert!(!expired.exists() && !future.exists());
        assert_eq!(std::fs::read_dir(folder.join("expired")).unwrap().count(), 2);
        assert_eq!(rig.registry.fresh_restart_requests(vec![fresh], now + Duration::from_secs(1)).len(), 0, "a request still ran after aging in the replay worker");
    }

    #[test]
    fn restart_admission_checks_current_write_access_before_resuming_input_or_keys() {
        let rig = rig("restart-revoked-input");
        for level in ["admin", "write", "read"] {
            for keys in [false, true] {
                let principal = Some(HeldPrincipal { device: Some("removed-device".into()), level: Some(level.into()), operator: "paired page".into() });
                let request = if keys {
                    HeldRequest::Keys { session: "absent-session".into(), bytes: b"status\r".to_vec(), typed: true, principal }
                } else {
                    HeldRequest::Input { session: "absent-session".into(), text: "/status".into(), input_id: None, principal }
                };
                let why = rig.registry.replay_restart_request(request).unwrap_err();
                assert!(why.contains("write access"), "a revoked/read-only {level} principal reached session resume: {why}");
                assert!(rig.registry.inner.sessions.lock().unwrap().is_empty());
            }
        }
    }



    #[test]
    fn restart_admission_finishes_replay_before_the_page_server_can_open() {
        let (rig, id, _, _, _) = a_page_driving_a_session_a_terminal_watches("restart-replay-before-pages");
        let path = rig.registry.store_restart_request(&HeldRequest::Input { session: id.clone(), text: "/status".into(), input_id: Some("before-pages".into()), principal: None }).unwrap();
        assert!(rig.registry.hold_for_restart(|| true, |clear| *clear).unwrap());
        let registry = rig.registry.clone();
        let (started, starting) = std::sync::mpsc::channel();
        let (sent, received) = std::sync::mpsc::channel();
        let replay = std::thread::spawn(move || { started.send(()).unwrap(); registry.replay_restart_requests(); sent.send(()).unwrap(); });
        starting.recv_timeout(Duration::from_secs(5)).unwrap();
        let returned_before_admission = received.recv_timeout(Duration::from_millis(100));
        rig.registry.release_restart_hold();
        replay.join().unwrap();
        wait_for(|| !path.exists(), "held input to be admitted before pages open");
        rig.registry.end(&id).unwrap();
        assert!(returned_before_admission.is_err(), "page startup could race the unfinished held-input replay");
    }

    #[test]
    fn restart_admission_checks_the_deadline_when_releasing_a_live_waiter() {
        for (age, should_admit) in [
            (Duration::from_secs(600) - Duration::from_nanos(1), true),
            (Duration::from_secs(600), false),
        ] {
            let rig = rig("restart-live-expiry");
            assert!(rig.registry.hold_for_restart(|| true, |clear| *clear).unwrap());
            let folder = rig.registry.home.join("restart-held");
            let registry = rig.registry.clone();
            let clock_folder = folder.clone();
            let entrant = std::thread::spawn(move || {
                let request = HeldRequest::Input { session: "held-session".into(), text: "/status".into(), input_id: None, principal: None };
                registry.admit_request_with_clock(Some(request), || {
                    let entry = std::fs::read_dir(clock_folder).unwrap().filter_map(Result::ok).find(|entry| entry.path().extension().is_some_and(|ext| ext == "json")).unwrap();
                    let name = entry.file_name();
                    let (stamp, _) = name.to_str().unwrap().split_once('-').unwrap();
                    std::time::UNIX_EPOCH + Duration::from_nanos(stamp.parse().unwrap()) + age
                }).map(|_| ())
            });
            wait_for(|| std::fs::read_dir(&folder).is_ok_and(|entries| entries.filter_map(Result::ok).any(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))), "the live request to be stored");
            let entry = std::fs::read_dir(&folder).unwrap().filter_map(Result::ok).find(|entry| entry.path().extension().is_some_and(|ext| ext == "json")).unwrap();
            rig.registry.release_restart_hold();
            let result = entrant.join().unwrap();
            assert_eq!(result.is_ok(), should_admit, "the live request crossed its admission deadline: {result:?}");
            assert!(!entry.path().exists());
            assert_eq!(folder.join("expired").join(entry.file_name()).exists(), !should_admit);
        }
    }

    #[test]
    fn restart_admission_runs_released_input_even_when_its_saved_copy_cannot_be_removed() {
        let (rig, id, session, _, _) = a_page_driving_a_session_a_terminal_watches("restart-release-copy");
        assert!(rig.registry.hold_for_restart(|| true, |clear| *clear).unwrap());
        let registry = rig.registry.clone();
        let session_id = id.clone();
        let entrant = std::thread::spawn(move || registry.input_composed_identified(&session_id, "/status", None, Some("release-copy")));
        let folder = rig.registry.home.join("restart-held");
        wait_for(|| std::fs::read_dir(&folder).is_ok_and(|entries| entries.count() == 1), "the released input to be stored");
        let path = std::fs::read_dir(&folder).unwrap().next().unwrap().unwrap().path();
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        rig.registry.release_restart_hold();
        let answer = entrant.join().unwrap();
        if answer.is_ok() { wait_for(|| session.input.lock().unwrap().consumed > 0, "the released input to run"); }
        rig.registry.end(&id).unwrap();
        assert!(answer.is_ok(), "the released request was refused even though its copy remains: {answer:?}");
        assert!(rig.registry.warnings_now().iter().any(|said| said.contains("admitted now") && said.contains(&path.display().to_string())), "the operator was not told to remove the retained copy");
    }

    fn hold_a_resume(registry: &Registry, id: &str) -> std::path::PathBuf {
        let layout = crate::storage::Layout::at(registry.home());
        let project = crate::session::Meta::read(&layout, id).unwrap().project_path;
        registry.store_restart_request(&HeldRequest::Start {
            project,
            resume: Some(id.to_string()),
            model: None,
            asked: crate::daemon::protocol::Asked::default(),
            first_task: None,
            task: Some("/status".into()),
            principal: None,
        }).unwrap()
    }

    #[test]
    fn restart_held_resumes_deliver_tasks_to_the_session_picked_up_in_the_same_replay() {
        if let Some(reason) = crate::enforcement::scratch_short_of(8 * 1024 * 1024) {
            crate::enforcement::stood_down("held resume replay", Some(&reason), "cargo test --lib restart_held_resumes_deliver_tasks_to_the_session_picked_up_in_the_same_replay -- --nocapture");
            return;
        }
        for (task, first_task) in [
            (Some("/status".into()), None),
            (None, Some(FirstTask { text: "/status".into(), from_the_operator: false })),
            (None, None),
        ] {
            let (rig, id, session, _, _) = a_page_driving_a_session_a_terminal_watches("held-resumes-in-one-replay");
            let layout = crate::storage::Layout::at(rig.registry.home());
            let first = hold_a_resume(&rig.registry, &id);
            let has_task = task.is_some() || first_task.is_some();
            let second = rig.registry.store_restart_request(&HeldRequest::Start {
                project: crate::session::Meta::read(&layout, &id).unwrap().project_path,
                resume: Some(id.clone()),
                model: None,
                asked: Default::default(),
                first_task,
                task,
                principal: None,
            }).unwrap();
            assert!(first < second, "the task-bearing pickup must replay first");
            rig.registry.notify_shutdown();
            rig.registry.detach_remaining();
            wait_for(|| session.finished.load(Ordering::SeqCst), "the original worker to detach");

            let next = Registry::new(rig.registry.home(), Broker::new());
            next.replay_restart_requests();
            let resumed = next.get(&id).expect("the first held resume must pick up the session");
            let expected = typed_line("/status").len() as u64 * if has_task { 2 } else { 1 };
            wait_for(|| resumed.input.lock().unwrap().consumed >= expected, "each held task to reach the running session");
            assert_eq!(resumed.input.lock().unwrap().consumed, expected);
            assert!(!first.exists() && !second.exists(), "replay left a processed request on disk");
            let log = std::fs::read_to_string(layout.daemon_log()).unwrap_or_default();
            assert_eq!(log.contains("queued for the session resumed by an earlier held request"), has_task, "{log}");
            assert!(!log.contains("was consumed because the session was already picked up"), "{log}");

            next.notify_shutdown();
            next.detach_remaining();
            wait_for(|| resumed.finished.load(Ordering::SeqCst), "the replay worker to detach");
            let following = Registry::new(rig.registry.home(), Broker::new());
            following.replay_restart_requests();
            assert!(following.get(&id).is_none(), "a second restart replayed an already processed request");
        }
    }

    #[test]
    fn restart_held_resume_keeps_an_ended_sessions_request_and_logs_the_refusal() {
        let (rig, id, session, _, _) = a_page_driving_a_session_a_terminal_watches("held-resume-ended-session");
        let layout = crate::storage::Layout::at(rig.registry.home());
        let path = hold_a_resume(&rig.registry, &id);
        let saved = std::fs::read(&path).unwrap();
        rig.registry.end(&id).unwrap();
        wait_for(|| session.finished.load(Ordering::SeqCst), "the original worker to end");
        let ended_as = crate::session::Meta::read(&layout, &id).unwrap().state;
        assert!(ended_as.is_terminal());

        let next = Registry::new(rig.registry.home(), Broker::new());
        next.replay_restart_requests();
        if let Some(reopened) = next.get(&id) {
            next.end(&id).unwrap();
            wait_for(|| reopened.finished.load(Ordering::SeqCst), "the reopened worker to end");
            panic!("held replay reopened a session that ended during the restart");
        }
        assert_eq!(crate::session::Meta::read(&layout, &id).unwrap().state, ended_as);
        assert_eq!(std::fs::read(&path).expect("the ended session's held request disappeared"), saved);
        let log = std::fs::read_to_string(layout.daemon_log()).unwrap_or_default();
        assert!(log.lines().any(|line| line.contains("remains on disk") && line.contains(&format!("Session {id} has already ended"))), "the ended-session refusal was not recorded in the daemon log: {log}");
    }

    #[test]
    fn a_held_start_is_rechecked_for_the_access_its_file_reading_needs() {
        let rig = rig("restart-start-context-level");
        super::super::credentials::set_a_one_round_password(&rig.registry.home);
        let device = super::super::devices::pair_a_launch_page(&rig.registry.home, "Desk", super::super::levels::Level::Write, &"12".repeat(32), None).unwrap();
        let project = rig.dir.join("proj").display().to_string();
        let start = |yes_fs_read: Vec<String>| HeldRequest::Start {
            project: project.clone(), resume: None, model: None, asked: crate::daemon::protocol::Asked { yes_fs_read, ..Default::default() }, first_task: None, task: None,
            principal: Some(HeldPrincipal { device: Some(device.clone()), level: Some("write".into()), operator: "paired page".into() }),
        };
        let plain = rig.registry.replay_restart_request(start(Vec::new()));
        assert!(!plain.as_ref().err().is_some_and(|why| why.contains("more access")), "the control failed: a plain held start from a write device was refused for its access: {plain:?}");
        if let Ok(RestartReplay::Dispatched) = plain {
            let ids: Vec<String> = rig.registry.inner.sessions.lock().unwrap().keys().cloned().collect();
            for id in ids { let _ = rig.registry.end(&id); }
        }
        let widened = rig.registry.replay_restart_request(start(vec![rig.dir.display().to_string()])).unwrap_err();
        assert!(widened.contains("more access"), "a held start reading beyond its project ran for a device below admin: {widened}");
    }

    #[test]
    fn restart_admission_checks_lockdown_before_resuming_input_or_keys() {
        let rig = rig("restart-lockdown-input");
        super::super::credentials::set_a_one_round_password(&rig.registry.home);
        let device = super::super::devices::pair_a_launch_page(&rig.registry.home, "Desk", super::super::levels::Level::Write, &"11".repeat(32), None).unwrap();
        for locked in [false, true] {
            if locked { super::super::devices::lock_down(&rig.registry.home).unwrap(); }
            for keys in [false, true] {
                let principal = Some(HeldPrincipal { device: Some(device.clone()), level: Some("write".into()), operator: "paired page".into() });
                let request = if keys {
                    HeldRequest::Keys { session: "absent-session".into(), bytes: b"status\r".to_vec(), typed: true, principal }
                } else {
                    HeldRequest::Input { session: "absent-session".into(), text: "/status".into(), input_id: None, principal }
                };
                let why = rig.registry.replay_restart_request(request).unwrap_err();
                assert_eq!(why.contains(super::super::devices::LOCKED_DOWN), locked, "the current lockdown was not applied before session resume: {why}");
                assert!(rig.registry.inner.sessions.lock().unwrap().is_empty());
            }
        }
    }

    #[test]
    fn restart_admission_refuses_to_replay_an_invalid_remote_principal() {
        assert!(HeldPrincipal::from_json(&json!({"device": "remote", "level": "owner", "operator": "remote"})).is_none());
        assert!(HeldPrincipal::from_json(&json!({"device": "remote", "level": null, "operator": "remote"})).is_none());
        let principal = HeldPrincipal::from_json(&json!({"device": null, "level": "read", "operator": "remote"})).unwrap();
        assert_eq!(principal.remote_level(std::path::Path::new("/nonexistent")), Some(super::super::levels::Level::Read));
    }

    fn rig(tag: &str) -> Rig {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-registry-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).unwrap();
        std::fs::create_dir_all(dir.join("proj")).unwrap();
        let registry = Registry::new(dir.join("home"), Broker::new());
        Rig { dir, registry }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn wait_for<F: Fn() -> bool>(predicate: F, what: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if predicate() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out waiting for {what}");
    }

    fn changed_frames(sink: &Collector) -> usize {
        sink.frames
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|frame| matches!(frame, ServerMessage::Changed { .. }))
            .count()
    }

    #[test]
    fn a_session_row_reads_its_state_and_how_long_it_has_held_it_as_one_pair() {
        let rig = rig("state-row-pair");
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        let since = session.state_since.lock().unwrap();
        let reader = std::thread::spawn({
            let session = session.clone();
            move || session.row()
        });
        let until = Instant::now() + Duration::from_secs(5);
        let mut held_while_reading = false;
        while !held_while_reading && Instant::now() < until {
            held_while_reading = matches!(session.state.try_lock(), Err(std::sync::TryLockError::WouldBlock));
            std::thread::sleep(Duration::from_millis(1));
        }
        drop(since);
        let row = reader.join().unwrap();
        rig.registry.end(&id).unwrap();
        assert!(row["state_secs"].is_u64(), "{row}");
        assert!(
            held_while_reading,
            "a row read its state, let it go, and then read since when, so a state change between \
             the two labels one state with another's duration"
        );
    }

    #[test]
    fn a_session_row_keeps_its_model_and_fallback_in_one_snapshot() {
        let rig = rig("model-row-overlap");
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        let changed = |index: u64, fallback: bool| crate::events::Event::new(
            index, crate::events::clock::now_iso8601(), id.clone(),
            if fallback { "model_fallback" } else { "model_change" },
            [("to_model".to_string(), json!(format!("{}-{index}", if fallback { "backup" } else { "primary" })))].into_iter().collect(),
        );
        session.follow_the_model(&changed(0, false));
        let ready = Arc::new(std::sync::Barrier::new(2));
        let done = Arc::new(AtomicBool::new(false));
        let writer = std::thread::spawn({
            let (session, ready, done, id) = (session.clone(), ready.clone(), done.clone(), id.clone());
            move || {
                ready.wait();
                for index in 1..=20_000 {
                    for (kind, prefix) in [("model_change", "primary"), ("model_fallback", "backup")] {
                        session.follow_the_model(&crate::events::Event::new(index, String::new(), id.clone(), kind,
                            [("to_model".to_string(), json!(format!("{prefix}-{index}")))].into_iter().collect()));
                    }
                }
                done.store(true, Ordering::SeqCst);
            }
        });
        ready.wait();
        let mut rows = 0;
        let mut torn = 0;
        while rows < 20_000 || !done.load(Ordering::SeqCst) {
            let row = session.row();
            let model = row["model"].as_str().unwrap();
            let fallback = row["fell_back_to"].as_str();
            if fallback.is_some_and(|backup| backup.strip_prefix("backup-") != model.strip_prefix("primary-"))
                || row["model_said"] != json!(crate::session::chosen::model_said(model, fallback)) { torn += 1; }
            rows += 1;
        }
        writer.join().unwrap();
        rig.registry.end(&id).unwrap();
        eprintln!("40,000 model changes/fallbacks against {rows} session rows; torn rows: {torn}");
        assert_eq!(torn, 0, "a row mixed model/fallback facts from different turns");
    }

    #[test]
    fn a_page_told_a_session_ended_is_never_told_it_went_back_to_running() {
        let rig = rig("steppedback");
        let project = rig.dir.join("proj").display().to_string();
        let id = rig.registry.start(&project, None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        let sink = Arc::new(Collector::default());
        rig.registry
            .attach_as(&id, 7, View::Events, Arc::clone(&sink) as Arc<dyn Sink>, 80, 24, Remedy::Command)
            .unwrap();
        let change = |from: &str, to: &str, why: &str| {
            serde_json::json!({"type": "session_state_change", "payload": {"from_state": from, "to_state": to, "reason": why}})
        };
        let forwarded_to = |to: &str| {
            sink.frames.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|frame| {
                matches!(frame, ServerMessage::Event { event, .. } if event["payload"]["to_state"] == to)
            }).count()
        };
        session.broadcast_event(change("running", "waiting_permission", "waiting_for_permission"));
        assert_eq!(forwarded_to("waiting_permission"), 1, "the control failed: a live session's transition was not forwarded");

        session.set_state(crate::session::state::State::Killed);
        session.broadcast_event(change("waiting_permission", "running", "permission_withdrawn"));
        session.broadcast_event(change("running", "killed", "operator_kill"));
        session.broadcast_event(serde_json::json!({"type": "session_end", "payload": {"final_state": "killed"}}));

        assert_eq!(
            forwarded_to("running"),
            0,
            "a page was told `killed` and then that the session went back to running: {:?}",
            sink.frames.lock().unwrap_or_else(|e| e.into_inner())
        );
        assert_eq!(forwarded_to("killed"), 1, "the transition into the end was held back too");
        assert!(sink.has(|frame| matches!(frame, ServerMessage::Event { event, .. } if event["type"] == "session_end")), "the ending itself was held back");
        let _ = rig.registry.kill(&id, true);
    }

    #[test]
    fn a_page_watching_events_does_not_resize_the_screen_a_terminal_set() {
        let rig = rig("eventsize");
        let project = rig.dir.join("proj").display().to_string();
        let id = rig.registry.start(&project, None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        let terminal = Arc::new(Collector::default());
        rig.registry
            .attach_as(&id, 3, View::Rendered, Arc::clone(&terminal) as Arc<dyn Sink>, 132, 41, Remedy::Command)
            .unwrap();
        assert_eq!(*session.size.lock().unwrap_or_else(|e| e.into_inner()), (132, 41), "the control failed: a terminal's size was not taken");
        rig.registry.detach_client(&id, 3, "test");
        let page = Arc::new(Collector::default());
        let role = rig.registry
            .attach_as(&id, 4, View::Events, Arc::clone(&page) as Arc<dyn Sink>, 80, 24, Remedy::Command)
            .unwrap();
        let size = *session.size.lock().unwrap_or_else(|e| e.into_inner());
        let _ = rig.registry.kill(&id, true);
        assert_eq!(role, Role::Interactive, "the control failed: the page did not become the interactive client");
        assert_eq!(size, (132, 41), "a page that draws no screen set the session's screen to the parser's default size");
    }

    #[test]
    fn a_change_in_the_readouts_is_announced_and_an_unchanged_one_is_not() {
        use crate::cli::ui::screen::Io;
        let rig = rig("readoutsannounced");
        let project = rig.dir.join("proj").display().to_string();
        let id = rig.registry.start(&project, None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        let sink = Arc::new(Collector::default());
        rig.registry
            .attach_as(&id, 1, View::Events, Arc::clone(&sink) as Arc<dyn Sink>, 80, 24, Remedy::Command)
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let readouts = |cost: f64, used: u64| crate::cli::ui::statusbar::Readouts {
            context_used: used,
            context_estimated: false,
            context_total: 0,
            adapter: "openai".to_string(),
            provider: "custom".to_string(),
            self_hosted: false,
            reported_cost: Some(cost),
            cost_before_this_run: None,
            cost_missed: false,
            token_rate: None,
        };
        let mut io = SocketIo::new(Arc::clone(&session));
        let before = changed_frames(&sink);
        io.readouts(&readouts(0.0125, 140));
        let after_a_change = changed_frames(&sink);
        io.readouts(&readouts(0.0125, 140));
        let after_the_same = changed_frames(&sink);
        let held = session.readouts.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let _ = rig.registry.kill(&id, true);
        assert_eq!(held.as_ref().and_then(|r| r["context_used"].as_u64()), Some(140), "the control failed: the readouts were not kept: {held:?}");
        assert_eq!(
            after_a_change,
            before + 1,
            "the session's context and cost changed and no attached page was told, so its status line keeps the last turn's figures"
        );
        assert_eq!(after_the_same, after_a_change, "readouts that did not change were announced as a change");
    }

    #[test]
    fn the_status_line_readouts_carry_the_token_rate_and_its_clearing() {
        use crate::cli::ui::screen::Io;
        use crate::cli::ui::statusbar::{Counted, Readouts, TokenRate};
        let rig = rig("readoutsrate");
        let project = rig.dir.join("proj").display().to_string();
        let id = rig.registry.start(&project, None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        let sink = Arc::new(Collector::default());
        rig.registry
            .attach_as(&id, 1, View::Events, Arc::clone(&sink) as Arc<dyn Sink>, 80, 24, Remedy::Command)
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let rate = TokenRate { tokens: 100, seconds: 2.0, counted: Counted::Reported, streaming: false };
        let mut io = SocketIo::new(Arc::clone(&session));
        let before = changed_frames(&sink);
        io.readouts(&Readouts { context_used: 140, token_rate: Some(rate), ..Readouts::default() });
        let with_a_rate = session.readouts.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let after_a_rate = changed_frames(&sink);
        io.readouts(&Readouts { context_used: 140, token_rate: None, ..Readouts::default() });
        let cleared = session.readouts.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let after_clearing = changed_frames(&sink);
        let _ = rig.registry.kill(&id, true);
        assert_eq!(with_a_rate.as_ref().map(|held| held["token_rate"].clone()), Some(rate.rate_readout()), "the page's readouts do not carry the rate: {with_a_rate:?}");
        assert_eq!(cleared.as_ref().map(|held| held["token_rate"].clone()), Some(serde_json::Value::Null), "a cleared rate stayed on the page's readouts: {cleared:?}");
        assert_eq!((after_a_rate, after_clearing), (before + 1, before + 2), "a rate appearing or clearing was not announced to the page");
    }

    #[test]
    fn a_session_in_the_daemon_never_opens_an_editor_the_operator_cannot_see() {
        use crate::cli::settings::Ask;
        let rig = rig("editorunseen");
        let project = rig.dir.join("proj").display().to_string();
        let id = rig.registry.start(&project, None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        let screen = crate::cli::ui::screen::Screen::at(
            SocketIo::new(Arc::clone(&session)),
            crate::cli::ui::statusbar::Menu::new(Vec::new(), Vec::new(), Vec::new()),
            crate::cli::ui::statusbar::Readouts::default(),
            crate::cli::ui::Paint::Off, crate::storage::scratch::root(),
        );
        let reaches = screen.an_editor_reaches_the_operator();
        let _ = rig.registry.kill(&id, true);
        assert!(!reaches, "a prompt drawer in a daemon session would open an editor on the daemon, where the operator cannot see it");
    }

    #[test]
    fn each_question_a_session_asks_carries_its_own_number_while_it_is_open() {
        use crate::cli::ui::screen::Io;
        let rig = rig("questionnumber");
        let project = rig.dir.join("proj").display().to_string();
        let id = rig.registry.start(&project, None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let mut io = SocketIo::new(Arc::clone(&session));
        let numbered = |registry: &Registry| registry.status(&id).ok().map(|status| status["question"].clone());
        io.asking(true);
        let first = numbered(&rig.registry);
        io.asking(true);
        let still_first = numbered(&rig.registry);
        io.asking(false);
        let between = numbered(&rig.registry);
        io.asking(true);
        let second = numbered(&rig.registry);
        io.asking(false);
        let _ = rig.registry.kill(&id, true);
        let first = first.and_then(|first| first.as_u64());
        assert!(first.is_some(), "status names no question while one is asked");
        assert_eq!(still_first.and_then(|held| held.as_u64()), first, "a question still open took a new number");
        assert_eq!(between, Some(Value::Null), "status names a question while none is asked");
        assert!(
            second.and_then(|second| second.as_u64()).is_some_and(|second| Some(second) != first),
            "two questions asked one after the other carry one number, so an answer cannot name which it answers"
        );
    }

    #[test]
    fn an_answer_naming_a_question_no_longer_open_is_refused_and_one_naming_none_is_taken() {
        let rig = rig("answernamed");
        let sink = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, sink.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| sink.rendered().contains("RESOLUTE"), "the header");
        let session = rig.registry.get(&id).unwrap();
        let client = rig.registry.first_client_id(&id).expect("the starting terminal");
        let mut io = SocketIo::new(Arc::clone(&session));
        let numbered = || rig.registry.status(&id).ok().and_then(|status| status["question"].as_u64());
        crate::cli::ui::screen::Io::asking(&mut io, true);
        let first = numbered().expect("status names the open question");
        crate::cli::ui::screen::Io::asking(&mut io, false);
        crate::cli::ui::screen::Io::asking(&mut io, true);
        let second = numbered().expect("status names the next question");
        let queued = || session.input.lock().unwrap().queue.len();
        let before = queued();
        let stale = rig.registry.answer_the_open_question(&id, client, "for-the-first", false, Some(first));
        assert!(matches!(stale, Err(Unanswered::NotThisQuestion)), "an answer typed for a question that has closed was not refused");
        assert_eq!(queued(), before, "an answer typed for a question that has closed reached the next one");
        let current = rig.registry.answer_the_open_question(&id, client, "for-the-second", false, Some(second));
        assert!(current.is_ok(), "the control failed: an answer naming the open question was refused");
        { let mut input = session.input.lock().unwrap(); input.queue.clear(); input.identities.clear(); }
        let older = rig.registry.answer_the_open_question(&id, client, "from-an-older-page", false, None);
        assert!(older.is_ok(), "an answer from a page that names no question is no longer taken");
        crate::cli::ui::screen::Io::asking(&mut io, false);
        let _ = rig.registry.kill(&id, true);
    }

    #[test]
    fn an_open_question_reads_the_next_answer_instead_of_eof_after_a_client_left() {
        use crate::cli::ui::screen::Io;
        let rig = rig("questionread");
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        session.close_input();
        wait_for(|| session.finished.load(Ordering::SeqCst), "the control worker ending");
        *session.input.lock().unwrap_or_else(|e| e.into_inner()) = Input::default();
        session.set_state(crate::session::state::State::WaitingUserInput);
        session.asking.store(true, Ordering::SeqCst);
        let mut io = SocketIo::new(Arc::clone(&session));
        let (send, heard) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut bytes = [0; 16];
            let read = io.read(&mut bytes).unwrap();
            send.send((read, bytes)).unwrap();
        });
        std::thread::sleep(Duration::from_millis(150));
        let early = heard.try_recv();
        session.push_input(b"answer");
        let result = if let Ok(result) = early { result } else { heard.recv_timeout(Duration::from_secs(2)).unwrap() };
        reader.join().unwrap();
        assert_eq!(result.0, 6, "an open question returned EOF when its client left");
        assert_eq!(&result.1[..6], b"answer");
    }

    #[test]
    fn keys_a_terminal_relays_as_typed_are_told_apart_from_input_sent_whole() {
        use crate::cli::ui::screen::Io;
        let rig = rig("typedkeys");
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        session.close_input();
        wait_for(|| session.finished.load(Ordering::SeqCst), "the control worker ending");
        *session.input.lock().unwrap_or_else(|e| e.into_inner()) = Input::default();
        session.set_state(crate::session::state::State::WaitingUserInput);
        session.push_live_input_from(b"y", None, true).unwrap();
        session.push_identified_input_from(b"n", None, None).unwrap();
        session.push_live_input_from(b"s", None, false).unwrap();
        let mut io = SocketIo::new(Arc::clone(&session));
        let read = |io: &mut SocketIo| { let mut bytes = [0u8; 16]; let read = io.read(&mut bytes).unwrap(); (String::from_utf8_lossy(&bytes[..read]).to_string(), io.last_read_was_typed()) };
        let reads = [read(&mut io), read(&mut io), read(&mut io)];
        let window = io.answer_arming();
        let _ = rig.registry.kill(&id, true);
        assert_eq!(reads, [("y".to_string(), true), ("n".to_string(), false), ("s".to_string(), false)], "keys relayed as typed were not told apart from input sent whole");
        assert!(window >= Duration::from_millis(200), "the daemon's questions give typed keys no window: {window:?}");
    }

    #[test]
    fn an_open_question_does_not_make_an_absent_clients_socket_readable() {
        use crate::cli::ui::screen::Io;
        let rig = rig("questionpoll");
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the idle prompt");
        let mut io = SocketIo::new(Arc::clone(&session));
        io.asking(true);
        let started = Instant::now();
        let ready = io.poll(100);
        let waited = started.elapsed();
        io.asking(false);
        let idle_ready = io.poll(100);
        let _ = rig.registry.kill(&id, true);
        assert!(!ready, "a question returned EOF readiness just because its client left");
        assert!(waited >= Duration::from_millis(90), "the poll never waited: {waited:?}");
        assert!(!idle_ready, "an idle prompt must keep waiting when its client leaves");
    }

    #[test]
    fn a_socket_is_ready_to_read_whenever_a_read_would_return() {
        use crate::cli::ui::screen::Io;
        let rig = rig("pollready");
        let project = rig.dir.join("proj").display().to_string();
        let id = rig.registry.start(&project, None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        let mut io = SocketIo::new(Arc::clone(&session));
        let started = std::time::Instant::now();
        let ready_while_open = io.poll(100);
        let waited = started.elapsed();
        session.close_input();
        let ready_once_closed = io.poll(5_000);
        let mut bytes = [0u8; 8];
        let read_once_closed = io.read(&mut bytes).unwrap();
        let _ = rig.registry.kill(&id, true);
        assert!(!ready_while_open, "control: an open session with nothing typed read as ready");
        assert!(waited >= Duration::from_millis(90), "control: the poll did not wait out its time: {waited:?}");
        assert!(ready_once_closed, "a closed input read as not ready, so a question waiting on it would wait out its time");
        assert_eq!(read_once_closed, 0);
    }

    #[test]
    fn a_preparing_arrival_uses_elapsed_time_even_when_its_wall_stamp_is_ahead() {
        let at = Instant::now();
        let wall = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();
        let future = format!("{ARRIVING}{}-token", wall + 60_000);
        assert!(!holds_its_place_at(&future, Some(at - Duration::from_secs(31)), at), "a future wall stamp kept an expired preparing arrival in the queue");
        let past = format!("{ARRIVING}0-token");
        assert!(holds_its_place_at(&past, Some(at - Duration::from_secs(1)), at), "an old wall stamp evicted an arrival that has only prepared for one second");
    }

    #[test]
    fn a_session_stuck_preparing_holds_its_place_in_the_queue_only_for_a_while() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-registry-stuck-{}-{:?}",
            std::process::id(), std::thread::current().id()
        ));
        std::fs::create_dir_all(dir.join("home")).unwrap();
        std::fs::create_dir_all(dir.join("project")).unwrap();
        let registry = Registry::with_limit(dir.join("home"), Broker::new(), 1);
        let project = dir.join("project").display().to_string();
        let holder = registry.start(&project, None, None).unwrap();
        let slow = dir.join("slow");
        std::fs::create_dir_all(&slow).unwrap();
        let (entered, arrival) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let released = Arc::new(Mutex::new(released));
        *registry.inner.before_preparation.lock().unwrap() = Some(Arc::new({
            let (slow, entered, released) = (slow.clone(), entered.clone(), Arc::clone(&released));
            move |cwd| {
                if cwd == slow {
                    let _ = entered.send(Ok(()));
                    let _ = released.lock().unwrap().recv_timeout(Duration::from_secs(60));
                }
            }
        }));
        let preparing = std::thread::spawn({
            let registry = registry.clone();
            move || {
                let result = registry.start(&slow.display().to_string(), None, None);
                if let Err(error) = &result { let _ = entered.send(Err(error.clone())); }
                result
            }
        });
        arrival.recv_timeout(Duration::from_secs(10)).expect("the real start did not reach preparation").expect("the real start failed before preparation");
        let second = registry.start(&project, None, None).unwrap();
        assert_eq!(registry.get(&second).unwrap().state(), crate::session::state::State::Queued);
        let _ = registry.kill(&holder, true);
        let began = Instant::now();
        let started = loop {
            let running = registry.get(&second).is_some_and(|session| session.state() != crate::session::state::State::Queued);
            if running || began.elapsed() > Duration::from_secs(45) { break running; }
            std::thread::sleep(Duration::from_millis(100));
        };
        let waited = began.elapsed();
        let _ = release.send(());
        let first = preparing.join().unwrap().unwrap();
        let _ = registry.kill(&first, true);
        let _ = registry.kill(&second, true);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(started, "a session blocked in preparation held the queue past its deadline: {waited:?}");
        assert!(waited >= Duration::from_secs(20), "the session blocked in preparation did not hold its place: {waited:?}");
    }

    #[test]
    fn a_session_that_arrived_first_stays_ahead_of_one_that_prepared_faster() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-registry-arrival-{}-{:?}",
            std::process::id(), std::thread::current().id()
        ));
        let slow = dir.join("slow");
        let fast = dir.join("fast");
        for made in [dir.join("home"), slow.clone(), fast.clone()] {
            std::fs::create_dir_all(made).unwrap();
        }
        let (entered, arrival) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let released = Arc::new(Mutex::new(released));
        let registry = Registry::with_limit(dir.join("home"), Broker::new(), 2);
        *registry.inner.before_preparation.lock().unwrap() = Some(Arc::new({
            let (slow, entered, released) = (slow.clone(), entered.clone(), Arc::clone(&released));
            move |cwd| {
                if cwd == slow {
                    let _ = entered.send(Ok(()));
                    let _ = released.lock().unwrap().recv_timeout(Duration::from_secs(60));
                }
            }
        }));
        let holder = registry.start(&fast.display().to_string(), None, None).unwrap();
        let first = {
            let registry = registry.clone();
            let slow = slow.display().to_string();
            std::thread::spawn(move || {
                let result = registry.start(&slow, None, None);
                if let Err(error) = &result { let _ = entered.send(Err(error.clone())); }
                result
            })
        };
        arrival.recv_timeout(Duration::from_secs(10)).expect("the real start did not reach preparation").expect("the real start failed before preparation");
        let second = registry.start(&fast.display().to_string(), None, None).unwrap();
        let _ = release.send(());
        let first = first.join().unwrap().unwrap();
        let ahead = |id: &str| registry.sessions_ahead_of(id);
        let order = (ahead(&first), ahead(&second));
        for id in [&second, &first, &holder] {
            let _ = registry.kill(id, true);
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            matches!(order, (Some(0), Some(1))),
            "the session that arrived first is not first in the queue: it is at {:?} and the later one at {:?}",
            order.0,
            order.1
        );
    }

    #[test]
    fn a_mode_command_set_aside_for_a_question_keeps_its_origin() {
        struct HeldWarning {
            collector: Arc<Collector>,
            first: AtomicBool,
            ready: std::sync::mpsc::Sender<()>,
            released: Mutex<std::sync::mpsc::Receiver<()>>,
        }
        impl Sink for HeldWarning {
            fn device(&self) -> Option<String> { self.collector.device.clone() }
            fn asks_a_person(&self) -> bool { true }
            fn send(&self, frame: &ServerMessage) {
                self.collector.send(frame);
                if let ServerMessage::Output { bytes, .. } = frame
                    && String::from_utf8_lossy(bytes).contains("REBEL MODE")
                    && !self.first.swap(true, Ordering::SeqCst)
                {
                    self.ready.send(()).unwrap();
                    self.released.lock().unwrap().recv_timeout(Duration::from_secs(5)).unwrap();
                }
            }
        }
        let rig = rig("question-mode-origin");
        let device = paired(rig.registry.home(), "Tablet");
        super::super::devices::set_level(rig.registry.home(), &device, super::super::levels::Level::Admin).unwrap();
        let id = rig.registry.start(rig.dir.join("proj").to_str().unwrap(), None, None).unwrap();
        let collector = a_device_sink(&device);
        let (ready, began) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let sink = Arc::new(HeldWarning { collector: collector.clone(), first: AtomicBool::new(false), ready, released: Mutex::new(released) });
        rig.registry.attach_as(&id, 1, View::Rendered, sink, 80, 24, Remedy::Command).unwrap();
        rig.registry.input(&id, 1, "/rebel").unwrap();
        began.recv_timeout(Duration::from_secs(5)).unwrap();
        rig.registry.input_the_daemon_composed_by(&id, "/rebel off", "mcp-client-31").unwrap();
        release.send(()).unwrap();
        wait_for(|| collector.rendered().contains("Type REBEL to continue"), "the confirmation question");
        rig.registry.input(&id, 1, "REBEL").unwrap();
        let path = crate::storage::Layout::at(rig.registry.home()).session_events(&id);
        let changes = || -> Vec<Value> { std::fs::read_to_string(&path).unwrap().lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()).filter(|row| row["type"] == "mode_change").collect() };
        wait_for(|| changes().len() == 2, "the queued deactivation after confirmation");
        let actors: Vec<Value> = changes().iter().map(|row| row["payload"]["operator"].clone()).collect();
        rig.registry.kill(&id, true).unwrap();
        assert_eq!(actors, vec![json!(format!("device {device}")), json!("mcp-client-31")], "a set-aside command borrowed the question answer's origin");
    }

    #[test]
    fn queued_mode_commands_keep_each_commands_own_origin() {
        let rig = rig("queued-mode-origins");
        let device = paired(rig.registry.home(), "Tablet");
        super::super::devices::set_level(rig.registry.home(), &device, super::super::levels::Level::Admin).unwrap();
        let id = rig.registry.start(rig.dir.join("proj").to_str().unwrap(), None, None).unwrap();
        rig.registry.input_composed_from(&id, "/mode deep-reasoning", Some(a_device_sink(&device))).unwrap();
        rig.registry.input_the_daemon_composed_by(&id, "/mode off deep-reasoning", "mcp-client-29").unwrap();
        rig.registry.input_the_daemon_composed(&id, "/mode deep-reasoning").unwrap();
        let path = crate::storage::Layout::at(rig.registry.home()).session_events(&id);
        let changes = || -> Vec<Value> { std::fs::read_to_string(&path).unwrap().lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()).filter(|row| row["type"] == "mode_change").collect() };
        wait_for(|| changes().len() == 3, "all three queued mode changes");
        let actors: Vec<Value> = changes().iter().map(|row| row["payload"]["operator"].clone()).collect();
        rig.registry.kill(&id, true).unwrap();
        assert_eq!(actors, vec![json!(format!("device {device}")), json!("mcp-client-29"), json!(crate::cli::operator_name())], "a queued command borrowed another command's origin");
    }

    #[test]
    fn a_device_at_write_turns_rebel_off_by_typing_it() {
        let rig = rig("write-rebel-off");
        let home = rig.registry.home();
        let device = paired(home, "Tablet");
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        let rebel_on = || session.modes.lock().unwrap().iter().any(|mode| mode == crate::cli::ui::statusbar::REBEL);
        rig.registry.input_the_daemon_composed(&id, "/rebel").unwrap();
        wait_for(|| session.asking.load(Ordering::SeqCst), "the type-back question");
        rig.registry.input_the_daemon_composed(&id, "REBEL").unwrap();
        wait_for(rebel_on, "the control: Rebel Mode turned on at the machine");
        let watcher = paired(home, "Phone");
        super::super::devices::take_off(home, &watcher).unwrap();
        let _ = rig.registry.input_composed_from(&id, "/rebel off", Some(a_device_sink(&watcher)));
        std::thread::sleep(Duration::from_millis(500));
        let left_on_by_a_watcher = rebel_on();
        rig.registry.input_composed_from(&id, "/rebel off", Some(a_device_sink(&device))).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while rebel_on() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
        let still_on = rebel_on();
        rig.registry.kill(&id, true).unwrap();
        assert!(left_on_by_a_watcher, "a device at read turned Rebel Mode off by typing `/rebel off`");
        assert!(!still_on, "a device at write typed `/rebel off` and Rebel Mode stayed on");
    }

    #[test]
    fn a_device_mode_and_rebel_change_name_the_device_that_typed_them() {
        let rig = rig("mode-input-origin");
        let home = rig.registry.home();
        let device = paired(home, "Tablet");
        super::super::devices::set_level(home, &device, super::super::levels::Level::Admin).unwrap();
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        let sink = a_device_sink(&device);
        rig.registry.attach_as(&id, 1, View::Rendered, sink.clone(), 80, 24, Remedy::Command).unwrap();
        rig.registry.input(&id, 1, "/mode deep-reasoning").unwrap();
        wait_for(|| session.modes.lock().unwrap().iter().any(|mode| mode == "deep-reasoning"), "the device mode change");
        rig.registry.input(&id, 1, "/rebel").unwrap();
        wait_for(|| sink.rendered().contains("Type REBEL to continue"), "the device confirmation question");
        rig.registry.input(&id, 1, "REBEL").unwrap();
        wait_for(|| session.modes.lock().unwrap().iter().any(|mode| mode == crate::cli::ui::statusbar::REBEL), "the device Rebel change");
        rig.registry.input(&id, 1, "/rebel off").unwrap();
        wait_for(|| !session.modes.lock().unwrap().iter().any(|mode| mode == crate::cli::ui::statusbar::REBEL), "the device Rebel deactivation");
        let text = std::fs::read_to_string(crate::storage::Layout::at(home).session_events(&id)).unwrap();
        let changes: Vec<Value> = text.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()).filter(|row| row["type"] == "mode_change").collect();
        rig.registry.kill(&id, true).unwrap();
        assert_eq!(changes.len(), 3, "the control did not change the modes: {text}");
        assert!(changes.iter().all(|row| row["payload"]["operator"].as_str().is_some_and(|actor| actor.contains(&device))), "the changes lost their device origin: {changes:?}");
    }

    #[test]
    fn a_mode_change_tells_every_attached_client_the_session_changed() {
        let rig = rig("modechanged");
        let project = rig.dir.join("proj").display().to_string();
        let id = rig.registry.start(&project, None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();

        let sink = Arc::new(Collector::default());
        rig.registry
            .attach_as(&id, 1, View::Rendered, Arc::clone(&sink) as Arc<dyn Sink>, 80, 24, Remedy::Command)
            .unwrap();
        assert_eq!(changed_frames(&sink), 0, "a session announced a change before anything changed");

        rig.registry.input_the_daemon_composed(&id, "/mode deep-reasoning").unwrap();
        wait_for(
            || session.modes.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|m| m == "deep-reasoning"),
            "the session to take the mode",
        );
        wait_for(|| changed_frames(&sink) > 0, "a session.changed frame on the rendered view");
        let frame = sink
            .frames
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|frame| matches!(frame, ServerMessage::Changed { .. }))
            .cloned();
        assert_eq!(
            frame,
            Some(ServerMessage::Changed { session_id: id.clone() }),
            "the frame does not name the session whose modes changed"
        );
        rig.registry.input_the_daemon_composed(&id, "/end").unwrap();
    }

    #[test]
    fn turning_rebel_mode_on_tells_every_attached_client_the_session_changed() {
        let rig = rig("rebelchanged");
        let project = rig.dir.join("proj").display().to_string();
        let id = rig.registry.start(&project, None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();

        let sink = Arc::new(Collector::default());
        rig.registry
            .attach_as(&id, 1, View::Rendered, Arc::clone(&sink) as Arc<dyn Sink>, 80, 24, Remedy::Command)
            .unwrap();

        rig.registry.input_the_daemon_composed(&id, "/rebel").unwrap();
        wait_for(|| sink.rendered().contains("Type REBEL to continue"), "the Rebel Mode question");
        rig.registry.input_the_daemon_composed(&id, "REBEL").unwrap();
        wait_for(
            || {
                session
                    .modes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .any(|m| m == crate::cli::ui::statusbar::REBEL)
            },
            "the session's modes to show Rebel Mode",
        );
        wait_for(|| changed_frames(&sink) > 0, "a session.changed frame for Rebel Mode");
        rig.registry.input_the_daemon_composed(&id, "/end").unwrap();
    }

    #[test]
    fn words_sent_before_a_question_is_drawn_do_not_answer_it() {
        let rig = rig("typedahead");
        let project = rig.dir.join("proj").display().to_string();
        let id = rig.registry.start(&project, None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        let sink = Arc::new(Collector::default());
        rig.registry
            .attach_as(&id, 1, View::Rendered, Arc::clone(&sink) as Arc<dyn Sink>, 80, 24, Remedy::Command)
            .unwrap();
        let rebel_on = || {
            session
                .modes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .any(|m| m == crate::cli::ui::statusbar::REBEL)
        };

        rig.registry.input_the_daemon_composed(&id, "/rebel").unwrap();
        rig.registry.input_the_daemon_composed(&id, &"x".repeat(8_000)).unwrap();
        rig.registry.input_the_daemon_composed(&id, "REBEL").unwrap();
        wait_for(|| sink.rendered().contains("Type REBEL to continue"), "the Rebel Mode question");
        std::thread::sleep(Duration::from_millis(500));
        assert!(!rebel_on(), "words sent before the question was drawn answered it");
        assert!(
            sink.rendered().contains("did not answer it"),
            "the page was not told its earlier words were set aside: {}",
            sink.rendered()
        );

        rig.registry.input_the_daemon_composed(&id, "REBEL").unwrap();
        wait_for(rebel_on, "the session's modes to show Rebel Mode after the answer");
        rig.registry.input_the_daemon_composed(&id, "/end").unwrap();
    }

    #[test]
    fn a_state_frame_is_sent_when_the_state_changes_and_not_otherwise() {
        let rig = rig("repeatstate");
        let project = rig.dir.join("proj").display().to_string();
        let id = rig.registry.start(&project, None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();

        let sink = Arc::new(Collector::default());
        rig.registry
            .attach_as(
                &id,
                1,
                View::Rendered,
                Arc::clone(&sink) as Arc<dyn Sink>,
                80,
                24,
                Remedy::Command,
            )
            .unwrap();

        for _ in 0..3 {
            session.set_state(crate::session::state::State::Killed);
        }

        let announced = sink
            .frames
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|frame| {
                matches!(frame, ServerMessage::State { state, .. } if state == "killed")
            })
            .count();
        assert_eq!(
            announced, 1,
            "one session ending announced itself {announced} times, so a page counting \
             what it is told does not see exactly one session end"
        );
    }

    #[test]
    fn the_frame_that_announces_a_state_is_sent_while_the_state_is_held() {
        let source = include_str!("registry.rs");
        let product = crate::reachability::strip_test_blocks(source);
        let product = product.as_str();
        assert_eq!(
            product.matches("fn set_state(").count(),
            1,
            "this file writes a session state in more than one place, so the \
             ordering below is asserted over whichever one comes first"
        );
        let body = product
            .split_once("fn set_state(")
            .map(|(_, after)| after.split_once("\n    }").map(|(b, _)| b).unwrap_or(after))
            .expect("this file writes a session state");

        let broadcast = body
            .find("self.broadcast_all(")
            .expect("the state it writes is announced to the clients");
        let release = body
            .find("drop(held)")
            .expect("the hold on the state is released by name");
        assert!(
            broadcast < release,
            "the state is written, the hold released, and the frame sent after it, \
             so two writes that are both accepted can deliver their frames in the \
             opposite order and a client is told the session is alive after being \
             told it died"
        );
    }

    #[test]
    fn a_session_that_has_settled_promotes_nobody_to_drive_it() {
        let rig = rig("promote-after-settle");
        let leaving = Arc::new(Collector::default());
        let next = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                rig.dir.join("proj").to_str().expect("a project path"),
                Some((View::Rendered, leaving.clone(), 80, 24)),
                None,
            )
            .expect("the session starts");
        let session = rig.registry.get(&id).expect("the session is registered");
        rig.registry
            .attach(&id, View::Rendered, next.clone(), 80, 24)
            .expect("a second client attaches");

        session.settle();
        let leaving_id = session
            .clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .first()
            .map(|c| c.id)
            .expect("the first client is attached");
        rig.registry.detach_client(&id, leaving_id, "left");

        let promoted = session
            .clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|c| c.role() == Role::Interactive);
        assert!(
            !promoted,
            "a client was made interactive on a session whose thread has gone, so \
             its keystrokes are queued into nothing"
        );
        assert!(
            !next.has(|frame| matches!(
                frame,
                ServerMessage::Attached {
                    role: Role::Interactive,
                    ..
                }
            )),
            "a client was told it is driving a session that has settled"
        );
    }

    #[test]
    fn a_kill_waits_for_the_session_to_say_it_ended() {
        let rig = rig("kill-settles");
        let sink = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                rig.dir.join("proj").to_str().expect("a project path"),
                Some((View::Rendered, sink, 80, 24)),
                None,
            )
            .expect("the session starts");
        let session = rig.registry.get(&id).expect("the session is registered");

        rig.registry.kill(&id, true).expect("the kill reports done");
        assert!(
            session.finished.load(Ordering::SeqCst),
            "the kill reported done while the session had not finished, so a read \
             of its log straight afterwards can still find no terminal state and a \
             live writer"
        );
    }

    #[test]
    fn a_session_that_does_not_settle_is_not_reported_as_one_that_did() {
        let rig = rig("kill-unsettled");
        let sink = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                rig.dir.join("proj").to_str().expect("a project path"),
                Some((View::Rendered, sink, 80, 24)),
                None,
            )
            .expect("the session starts");
        let session = rig.registry.get(&id).expect("the session is registered");
        assert!(
            !session.finished.load(Ordering::SeqCst),
            "the session finished before this could ask what an unfinished one \
             answers, so this case measures nothing"
        );

        let waited = Duration::from_millis(200);
        let started = Instant::now();
        let said = rig
            .registry
            .settled_within(&session, &id, waited)
            .expect_err("a session that had not finished was reported as finished");
        assert!(
            started.elapsed() >= waited,
            "the wait gave up early, so it is not the wait it says it is"
        );
        assert!(
            said.contains(&id) && said.contains("does not yet say it ended"),
            "the refusal does not say what is and is not known: {said}"
        );
    }

    #[test]
    fn a_started_session_renders_its_header_to_the_client() {
        let rig = rig("header");
        let sink = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, sink.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        assert!(id.starts_with("s_"), "{id}");

        wait_for(|| sink.rendered().contains("RESOLUTE"), "the header");
        assert!(
            sink.rendered().contains(env!("CARGO_PKG_VERSION")),
            "the header did not carry the version"
        );
        assert!(
            sink.has(|m| matches!(
                m,
                ServerMessage::Attached {
                    role: Role::Interactive,
                    ..
                }
            )),
            "the first client was not given interactive control"
        );
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn the_second_client_is_read_only_and_sees_the_same_bytes() {
        let rig = rig("readonly");
        let first = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, first.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| first.rendered().contains("RESOLUTE"), "the header");

        let second = Arc::new(Collector::default());
        let role = rig
            .registry
            .attach(
                &id,
                View::Rendered,
                second.clone() as Arc<dyn Sink>,
                100,
                30,
            )
            .unwrap();
        assert_eq!(role, Role::ReadOnly);

        rig.registry.input_the_daemon_composed(&id, "/end").unwrap();
        wait_for(
            || second.has(|m| matches!(m, ServerMessage::Closed { .. })),
            "the close frame",
        );
        assert!(
            first.has(|m| matches!(m, ServerMessage::Closed { .. })),
            "the interactive client was not told the session closed"
        );
    }

    #[test]
    fn a_read_only_client_cannot_send_input_either() {
        let rig = rig("cannot-send");
        let first = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, first.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| first.rendered().contains("RESOLUTE"), "the header");
        let interactive_id = rig.registry.first_client_id(&id).expect("no first client");

        let second = Arc::new(Collector::default());
        let role = rig
            .registry
            .attach(&id, View::Events, second.clone() as Arc<dyn Sink>, 100, 30)
            .unwrap();
        assert_eq!(
            role,
            Role::ReadOnly,
            "a client attaching beside an interactive one was given interactive \
             control, so the refusal below would be about the wrong thing"
        );
        let read_only_id = rig.registry.next_client_id() - 1;

        let refused = rig
            .registry
            .input(&id, read_only_id, "zzqqx")
            .expect_err("a client that may not type may not send a line either");
        assert!(
            refused.contains("interactive control"),
            "the refusal does not say why: {refused}"
        );

        rig.registry
            .input(&id, interactive_id, "/end")
            .expect("the interactive client drives the session");
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            !first.rendered().contains("zzqqx"),
            "a read-only client's line reached the session:\n{}",
            first.rendered()
        );
    }

    #[test]
    fn a_page_attaching_to_a_session_nobody_holds_may_drive_it() {
        let rig = rig("events-attach");
        let id = rig
            .registry
            .start(&rig.dir.join("proj").display().to_string(), None, None)
            .unwrap();
        let only = Arc::new(Collector::default());
        let role = rig
            .registry
            .attach(&id, View::Events, only.clone() as Arc<dyn Sink>, 100, 30)
            .unwrap();
        assert_eq!(
            role,
            Role::Interactive,
            "a client attaching to a session no other client holds was made read-only \
             for asking for events rather than a rendered terminal, so a page that is \
             the sole client can watch a session and never speak to it"
        );
        let client_id = rig.registry.next_client_id() - 1;
        rig.registry
            .input(&id, client_id, "/end")
            .expect("the sole client drives the session");
    }

    #[test]
    fn a_read_only_client_cannot_type() {
        let rig = rig("cannot-type");
        let first = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, first.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| first.rendered().contains("RESOLUTE"), "the header");
        let interactive_id = rig.registry.first_client_id(&id).expect("no first client");

        let second = Arc::new(Collector::default());
        rig.registry
            .attach(
                &id,
                View::Rendered,
                second.clone() as Arc<dyn Sink>,
                100,
                30,
            )
            .unwrap();
        let read_only_id = rig.registry.next_client_id() - 1;

        rig.registry.keys(&id, interactive_id, b"qqzzx").unwrap();
        wait_for(
            || first.rendered().contains("qqzzx"),
            "the interactive client's own typing to be echoed",
        );

        rig.registry.keys(&id, read_only_id, b"wwyyv").unwrap();
        rig.registry.keys(&id, read_only_id + 99, b"nnmmk").unwrap();
        std::thread::sleep(Duration::from_millis(200));

        for (who, text) in [("read-only", "wwyyv"), ("unknown", "nnmmk")] {
            assert!(
                !first.rendered().contains(text),
                "a {who} client's keystrokes reached the session:\n{}",
                first.rendered()
            );
            assert!(
                !second.rendered().contains(text),
                "a {who} client's keystrokes were echoed back to it:\n{}",
                second.rendered()
            );
        }
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn the_last_client_leaving_keeps_the_worker_live() {
        let rig = rig("detach");
        let sink = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, sink.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| sink.rendered().contains("RESOLUTE"), "the header");
        let client_id = rig.registry.next_client_id() - 1;

        rig.registry.detach_client(&id, client_id, CLIENT_LEFT);

        let session = rig.registry.get(&id).expect("the session was dropped");

        std::thread::sleep(Duration::from_millis(100));
        assert!(!session.finished.load(Ordering::SeqCst));
        assert_ne!(session.state(), crate::session::state::State::Detached);
        assert!(
            !session.state().is_terminal(),
            "walking away must never produce a terminal session"
        );
    }

    #[test]
    fn the_next_client_is_promoted_when_the_interactive_one_leaves() {
        let rig = rig("promote");
        let first = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, first.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| first.rendered().contains("RESOLUTE"), "the header");
        let first_id = rig.registry.next_client_id() - 1;

        let second = Arc::new(Collector::default());
        rig.registry
            .attach(
                &id,
                View::Rendered,
                second.clone() as Arc<dyn Sink>,
                100,
                30,
            )
            .unwrap();

        rig.registry.detach_client(&id, first_id, CLIENT_LEFT);
        wait_for(
            || {
                second.has(|m| {
                    matches!(
                        m,
                        ServerMessage::Attached {
                            role: Role::Interactive,
                            ..
                        }
                    )
                })
            },
            "the promotion",
        );
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn a_json_client_gets_events_and_no_rendered_bytes() {
        let rig = rig("json");
        let events = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Events, events.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            events.rendered().is_empty(),
            "an --json client was sent rendered terminal bytes"
        );
        let role = rig
            .registry
            .attach(&id, View::Events, events.clone() as Arc<dyn Sink>, 100, 30)
            .unwrap();
        assert_eq!(role, Role::ReadOnly);
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn a_json_client_receives_the_event_log_as_it_is_written() {
        let rig = rig("events");
        let events = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Events, events.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();

        rig.registry.input_the_daemon_composed(&id, "/end").unwrap();
        wait_for(
            || {
                events.has(|m| match m {
                    ServerMessage::Event { event, .. } => event["type"] == json!("session_end"),
                    _ => false,
                })
            },
            "the session_end event",
        );
        assert!(
            events.rendered().is_empty(),
            "a --json client was also sent rendered bytes"
        );
    }

    #[test]
    fn a_session_is_listed_while_it_lives_and_gone_when_it_ends() {
        let rig = rig("list");
        let sink = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, sink.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| sink.rendered().contains("RESOLUTE"), "the header");

        wait_for(
            || {
                rig.registry.list().first().map(|r| r["state"].clone())
                    == Some(json!("waiting_user_input"))
            },
            "the session to park on its prompt",
        );

        let rows = rig.registry.list();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["session_id"], json!(id));
        assert_eq!(rows[0]["state"], json!("waiting_user_input"));
        assert_eq!(rig.registry.active_count(), 1);

        let status = rig.registry.status(&id).unwrap();
        assert_eq!(status["waiting_permission"], json!(false));

        rig.registry.input_the_daemon_composed(&id, "/end").unwrap();
        wait_for(
            || rig.registry.list().is_empty(),
            "the session to leave the table",
        );
        assert!(
            rig.registry.status(&id).is_err(),
            "a completed session is still being reported as live"
        );
    }

    #[test]
    fn the_live_table_follows_the_log_rather_than_a_second_count() {
        let rig = rig("mirror");
        let sink = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, sink.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| sink.rendered().contains("RESOLUTE"), "the header");

        let session = rig.registry.get(&id).unwrap();
        wait_for(
            || session.state() == crate::session::state::State::WaitingUserInput,
            "the session to park on its operator",
        );

        rig.registry.input_the_daemon_composed(&id, "/end").unwrap();
        wait_for(|| rig.registry.list().is_empty(), "the session to finish");
    }

    #[test]
    fn the_terminal_that_started_a_session_and_attaches_to_it_sees_its_header_once() {
        let rig = rig("restart-attach");
        let terminal = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, terminal.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| terminal.rendered().contains("RESOLUTE"), "the header");
        let started_by = rig.registry.first_client_id(&id).expect("the terminal is the first client");
        rig.registry
            .attach_as(&id, started_by, View::Rendered, terminal.clone() as Arc<dyn Sink>, 100, 30, Remedy::Command)
            .unwrap();
        let headers = terminal.rendered().matches(env!("CARGO_PKG_VERSION")).count();
        assert_eq!(headers, 1, "the terminal that started the session was shown its header again when it attached:\n{}", terminal.rendered());
        let late = Arc::new(Collector::default());
        rig.registry.attach(&id, View::Rendered, late.clone() as Arc<dyn Sink>, 100, 30).unwrap();
        assert_eq!(late.rendered().matches(env!("CARGO_PKG_VERSION")).count(), 1, "a terminal attaching later was not shown what is already on screen");
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn listing_the_sessions_while_a_terminal_attaches_does_not_lock_the_session_up() {
        struct ListsOnceAttached {
            registry: Registry,
            attached: AtomicBool,
            listed: Mutex<Option<bool>>,
        }
        impl Sink for ListsOnceAttached {
            fn send(&self, message: &ServerMessage) {
                if matches!(message, ServerMessage::Attached { .. }) {
                    self.attached.store(true, Ordering::SeqCst);
                }
            }
            fn device(&self) -> Option<String> {
                let mut listed = self.listed.lock().unwrap_or_else(|e| e.into_inner());
                if self.attached.load(Ordering::SeqCst) && listed.is_none() {
                    let registry = self.registry.clone();
                    let (done, heard) = std::sync::mpsc::channel();
                    std::thread::spawn(move || {
                        let _ = done.send(registry.list().len());
                    });
                    *listed = Some(heard.recv_timeout(Duration::from_secs(5)).is_ok());
                }
                None
            }
            fn asks_a_person(&self) -> bool {
                true
            }
        }
        let rig = rig("list-while-attaching");
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the session to wait for input");
        let terminal = Arc::new(ListsOnceAttached { registry: rig.registry.clone(), attached: AtomicBool::new(false), listed: Mutex::new(None) });
        let attaching = {
            let (registry, id, sink) = (rig.registry.clone(), id.clone(), Arc::clone(&terminal));
            std::thread::spawn(move || registry.attach(&id, View::Rendered, sink as Arc<dyn Sink>, 100, 30).is_ok())
        };
        wait_for(|| terminal.listed.lock().unwrap_or_else(|e| e.into_inner()).is_some(), "the attaching terminal to be told what waits");
        let listed = *terminal.listed.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(listed, Some(true), "a session list taken while a terminal attached waited on the attaching session, which was waiting on the list: both lock up for good");
        assert!(attaching.join().unwrap(), "the control failed: the terminal was not attached");
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn a_client_attaching_while_output_is_written_sees_each_line_once() {
        let rig = rig("attach-race");
        let first = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, first.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| first.rendered().contains("RESOLUTE"), "the header");
        let session = rig.registry.get(&id).unwrap();
        let writer = std::thread::spawn({
            let session = session.clone();
            move || {
                for line in 0..3000 {
                    session.broadcast_output(format!("line-{line:05}\r\n").as_bytes());
                }
            }
        });
        let mut late = Vec::new();
        for _ in 0..40 {
            let client = Arc::new(Collector::default());
            rig.registry.attach(&id, View::Rendered, client.clone() as Arc<dyn Sink>, 100, 30).unwrap();
            late.push(client);
            std::thread::yield_now();
        }
        writer.join().unwrap();
        for client in late {
            let seen: Vec<u32> = client
                .rendered()
                .split("line-")
                .skip(1)
                .filter_map(|rest| rest.get(..5).and_then(|digits| digits.parse().ok()))
                .collect();
            let Some(&from) = seen.first() else { continue };
            let wanted: Vec<u32> = (from..3000).collect();
            assert_eq!(seen, wanted, "a client attaching while output was written saw a line twice or missed one");
        }
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn a_client_attaching_late_is_shown_what_is_already_on_screen() {
        let rig = rig("scrollback");
        let first = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, first.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| first.rendered().contains("RESOLUTE"), "the header");

        let late = Arc::new(Collector::default());
        rig.registry
            .attach(&id, View::Rendered, late.clone() as Arc<dyn Sink>, 100, 30)
            .unwrap();
        assert!(
            late.rendered().contains("RESOLUTE"),
            "a late client was attached to a blank screen"
        );
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn a_session_that_released_its_thread_is_picked_up_when_a_client_attaches() {
        let rig = rig("picked-up");
        let first = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, first.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| first.rendered().contains("RESOLUTE"), "the header");
        let session = rig.registry.get(&id).unwrap();
        wait_for(
            || session.state() == crate::session::state::State::WaitingUserInput,
            "the session to park on its operator",
        );

        let client_id = rig.registry.first_client_id(&id).unwrap();
        assert!(
            rig.registry
                .detach_client(&id, client_id, "client disconnected")
        );
        rig.registry.detach_remaining();
        wait_for(
            || session.finished.load(Ordering::SeqCst),
            "the session to release its thread",
        );

        let second = Arc::new(Collector::default());
        let taking = rig.registry.next_client_id();
        rig.registry
            .attach_as(
                &id,
                taking,
                View::Rendered,
                second.clone() as Arc<dyn Sink>,
                100,
                30,
                Remedy::Command,
            )
            .expect("attaching to a session that is not terminal gives you that session");
        wait_for(
            || second.rendered().contains("RESOLUTE"),
            "the session the second client attached to",
        );
        rig.registry.input(&id, taking, "hello").expect(
            "the client the session holds is not the one that attached, so everything \
             the operator types is refused",
        );

        let picked = rig.registry.get(&id).unwrap();
        assert!(
            !picked.finished.load(Ordering::SeqCst),
            "the session the client attached to has no thread, so nothing it types is read"
        );
        assert_eq!(
            rig.registry.detached_count(),
            0,
            "the session is still counted as one the daemon let go of"
        );
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn a_session_without_clients_can_still_be_asked_for_permission() {
        let rig = rig("picked-up-asks");
        let first = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, first.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| first.rendered().contains("RESOLUTE"), "the header");
        let session = rig.registry.get(&id).unwrap();
        wait_for(
            || session.state() == crate::session::state::State::WaitingUserInput,
            "the session to park on its operator",
        );
        let client_id = rig.registry.first_client_id(&id).unwrap();
        assert!(rig.registry.detach_client(&id, client_id, "client disconnected"));
        assert!(!session.finished.load(Ordering::SeqCst));

        let second = Arc::new(Collector::default());
        rig.registry
            .attach_as(
                &id,
                rig.registry.next_client_id(),
                View::Rendered,
                second.clone() as Arc<dyn Sink>,
                100,
                30,
                Remedy::Command,
            )
            .expect("the session is picked up");
        wait_for(|| second.rendered().contains("RESOLUTE"), "the picked-up session");

        let broker = rig.registry.broker().clone();
        let asking_id = id.clone();
        let asked = std::thread::spawn(move || {
            broker.request(super::super::perm::Pending { needs_user_password: false,
                session_id: asking_id,
                call_id: "c1".into(),
                tool: "Write".into(),
                summary: "notes.txt".into(),
                whole: "notes.txt".into(),
                classification: "write".into(),
                sandbox: "./notes.txt".into(),
                grant_scope: String::new(),
                folder_scope: String::new(),
                facts: vec!["Write  ./notes.txt".into()],
                details: Vec::new(),
                kind: "single".into(),
                heading: String::new(),
                confirm: false,
                answer: None,
                operator: None,
                reach: None,
            })
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !rig.registry.broker().is_waiting(&id) && !asked.is_finished() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if asked.is_finished() {
            panic!(
                "the picked-up session's question was answered before anyone saw it: {:?}",
                asked.join().unwrap()
            );
        }
        rig.registry.decide(&id, &rig.registry.broker().question_for_call(&id, "c1"), Answer::Once, "owner", None, None).unwrap();
        assert!(
            matches!(asked.join().unwrap(), super::super::perm::Outcome::Decided { answer: Answer::Once, .. }),
            "the operator's answer did not reach the call"
        );
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn a_session_this_daemon_has_not_run_is_picked_up_from_what_is_on_disk() {
        let rig = rig("from-disk");
        let first = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, first.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| first.rendered().contains("RESOLUTE"), "the header");
        let session = rig.registry.get(&id).unwrap();
        wait_for(
            || session.state() == crate::session::state::State::WaitingUserInput,
            "the session to park on its operator",
        );
        let client_id = rig.registry.first_client_id(&id).unwrap();
        rig.registry.detach_client(&id, client_id, CLIENT_LEFT);
        rig.registry.detach_remaining();
        wait_for(
            || session.finished.load(Ordering::SeqCst),
            "the session to release its thread",
        );

        let fresh = Registry::new(rig.dir.join("home"), Broker::new());
        assert!(
            fresh.get(&id).is_none(),
            "this walk is aimed at a daemon that has not run the session"
        );
        let sink = Arc::new(Collector::default());
        fresh
            .attach(&id, View::Rendered, sink.clone() as Arc<dyn Sink>, 100, 30)
            .expect("a session on disk that is not terminal is one an attach gives back");
        wait_for(
            || sink.rendered().contains("RESOLUTE"),
            "the session the client attached to",
        );
        let row = fresh
            .list()
            .into_iter()
            .find(|row| row["session_id"] == id.as_str())
            .expect("the session the daemon picked up is one it now holds");
        assert_eq!(
            row["project"],
            rig.dir.join("proj").display().to_string().as_str(),
            "the session was picked up against a directory other than the one it \
             was started in, so every path it reads and writes is somewhere else"
        );
        fresh.end(&id).unwrap();
    }

    #[test]
    fn a_session_on_disk_that_is_terminal_is_not_brought_back_by_attaching() {
        let rig = rig("terminal-disk");
        let sink = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, sink.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| sink.rendered().contains("RESOLUTE"), "the header");
        rig.registry.kill(&id, true).unwrap();
        wait_for(
            || rig.registry.get(&id).is_none(),
            "the killed session to leave the table this daemon keeps",
        );

        let again = Arc::new(Collector::default());
        let err = rig
            .registry
            .attach(&id, View::Rendered, again as Arc<dyn Sink>, 100, 30)
            .expect_err("a session the operator killed is not one an attach brings back");
        assert_eq!(
            err,
            Absent::Terminal {
                state: "killed".to_string(),
            }
            .told_to(&id, Remedy::Command),
            "the refusal does not say the session is terminal in the words every \
             surface is given for it, so an operator is told something different \
             about a session the daemon has only on disk"
        );
    }

    #[test]
    fn attaching_to_a_session_that_does_not_exist_says_what_to_run() {
        let rig = rig("missing");
        let sink = Arc::new(Collector::default());
        let err = rig
            .registry
            .attach("s_nope", View::Rendered, sink as Arc<dyn Sink>, 80, 24)
            .unwrap_err();
        assert!(err.contains("not one this daemon knows"), "{err}");
        assert!(err.contains("resolute sessions"), "{err}");
    }

    fn a_page_driving_a_session_a_terminal_watches(tag: &str) -> (Rig, String, Arc<Session>, Arc<Collector>, Arc<Collector>) {
        let rig = rig(tag);
        let page = Arc::new(Collector { page: true, ..Default::default() });
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Events, page.clone() as Arc<dyn Sink>, 80, 24)),
                None,
            )
            .unwrap();
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.input_waiting.load(Ordering::SeqCst), "the first prompt");
        let terminal = Arc::new(Collector::default());
        assert_eq!(rig.registry.attach_as(&id, 71, View::Rendered, terminal.clone() as Arc<dyn Sink>, 100, 30, Remedy::Command).unwrap(), Role::ReadOnly);
        (rig, id, session, page, terminal)
    }

    fn notices(sink: &Collector) -> Vec<String> {
        sink.frames.lock().unwrap_or_else(|e| e.into_inner()).iter().filter_map(|frame| match frame {
            ServerMessage::Notice { message } | ServerMessage::SessionNotice { message, .. } => Some(message.clone()),
            _ => None,
        }).collect()
    }

    fn last_role(sink: &Collector) -> Option<Role> {
        sink.frames.lock().unwrap_or_else(|e| e.into_inner()).iter().rev().find_map(|frame| match frame {
            ServerMessage::Attached { role, .. } => Some(*role),
            _ => None,
        })
    }

    #[test]
    fn agent_identity_is_redacted_for_live_and_late_rendered_clients() {
        if let Some(reason) = crate::enforcement::scratch_short_of(8 * 1024 * 1024) {
            crate::enforcement::stood_down("agent identity redaction", Some(&reason), "cargo test --lib agent_identity_is_redacted_for_live_and_late_rendered_clients -- --nocapture");
            return;
        }
        let (rig, id, session, _page, terminal) = a_page_driving_a_session_a_terminal_watches("agent-identity-redaction");
        let pipe = Arc::new(Collector { piped: true, ..Default::default() });
        rig.registry.attach_as(&id, 72, View::Rendered, pipe.clone() as Arc<dyn Sink>, 80, 24, Remedy::Command).unwrap();
        let secret = "configured-agent-secret-94827743";
        std::fs::write(rig.dir.join("home/config.toml"), format!("[secrets]\nserver_token = {secret:?}\n")).unwrap();
        let mut screen = crate::cli::ui::screen::Screen::at(SocketIo::new(session.clone()),
            crate::cli::ui::statusbar::Menu::new(vec![], vec![], vec![crate::cli::ui::statusbar::AgentEntry::new(secret)]),
            crate::cli::ui::statusbar::Readouts::default(), crate::cli::ui::Paint::On, rig.dir.clone());
        screen.reread_display_secrets(&rig.dir.join("proj"), &crate::storage::Layout::at(rig.dir.join("home")));
        screen.draw_header("test").unwrap();
        let preamble = String::from_utf8(session.terminal_preamble.lock().unwrap().clone()).unwrap();
        let late = Arc::new(Collector { piped: true, ..Default::default() });
        rig.registry.attach_as(&id, 73, View::Rendered, late.clone() as Arc<dyn Sink>, 80, 24, Remedy::Command).unwrap();
        let late_terminal = Arc::new(Collector::default());
        rig.registry.attach_as(&id, 74, View::Rendered, late_terminal.clone() as Arc<dyn Sink>, 100, 30, Remedy::Command).unwrap();
        let mut ordinary = crate::cli::ui::screen::Screen::at(SocketIo::new(session.clone()),
            crate::cli::ui::statusbar::Menu::new(vec![], vec![], vec![crate::cli::ui::statusbar::AgentEntry::new("ordinary-agent")]),
            crate::cli::ui::statusbar::Readouts::default(), crate::cli::ui::Paint::On, rig.dir.clone());
        ordinary.reread_display_secrets(&rig.dir.join("proj"), &crate::storage::Layout::at(rig.dir.join("home")));
        ordinary.draw_header("test").unwrap();
        let cfg = crate::config::load(&crate::config::load::Paths { system_dir: rig.dir.join("no-system"), user_dir: rig.dir.join("home"), project_dir: rig.dir.join("proj/.resolute") }).unwrap();
        let redacted = crate::sandbox::redaction::from_config(Some(&cfg)).redact(secret).0;
        assert_ne!(redacted, secret);
        assert!(pipe.rendered().contains("Agent ordinary-agent") && late.rendered().contains("Agent ordinary-agent"));
        assert!(!preamble.contains(secret), "the terminal preamble retained the configured agent label: {preamble:?}");
        assert!(preamble.contains(&redacted) && preamble.contains('\u{1b}'));
        assert!(!terminal.rendered().contains(secret));
        assert!(late_terminal.has(|frame| matches!(frame, ServerMessage::TerminalPreamble { bytes, .. } if String::from_utf8_lossy(bytes).contains(&redacted) && !String::from_utf8_lossy(bytes).contains(secret))));
        assert!(!pipe.rendered().contains(secret) && pipe.rendered().contains(&redacted), "the live pipe received an unredacted agent identity");
        assert!(!late.rendered().contains(secret) && late.rendered().contains(&redacted), "the late pipe replayed an unredacted agent identity");
        let cached = session.plain_scrollback.lock().unwrap().replay_output(&id);
        assert!(!String::from_utf8_lossy(&cached).contains(secret));
    }

    #[test]
    fn mixed_clients_and_late_replay_keep_logical_answer_lines() {
        if let Some(reason) = crate::enforcement::scratch_short_of(8 * 1024 * 1024) {
            crate::enforcement::stood_down("logical terminal replay", Some(&reason), "cargo test --lib mixed_clients_and_late_replay_keep_logical_answer_lines -- --nocapture");
            return;
        }
        let (rig, id, session, _page, terminal) = a_page_driving_a_session_a_terminal_watches("logical-answer-lines");
        let pipe = Arc::new(Collector { piped: true, ..Default::default() });
        rig.registry.attach_as(&id, 72, View::Rendered, pipe.clone() as Arc<dyn Sink>, 40, 24, Remedy::Command).unwrap();
        let mut screen = crate::cli::ui::screen::Screen::at(SocketIo::new(session),
            crate::cli::ui::statusbar::Menu::new(vec![], vec![], vec![]),
            crate::cli::ui::statusbar::Readouts::default(), crate::cli::ui::Paint::On, rig.dir.clone());
        let secret = "configured-answer-secret-59044278";
        std::fs::write(rig.dir.join("home/config.toml"), format!("[secrets]\nserver_token = {secret:?}\n")).unwrap();
        screen.reread_display_secrets(&rig.dir.join("proj"), &crate::storage::Layout::at(rig.dir.join("home")));
        let path = format!("/tmp/{}", "segment".repeat(40));
        let text = format!("# Heading\n{path}\n{}\n/tmp/{secret}", "token".repeat(60));
        screen.agent_response(&text).unwrap();
        let cfg = crate::config::load(&crate::config::load::Paths { system_dir: rig.dir.join("no-system"), user_dir: rig.dir.join("home"), project_dir: rig.dir.join("proj/.resolute") }).unwrap();
        let redacted = crate::sandbox::redaction::from_config(Some(&cfg)).redact(&text).0;
        assert!(!redacted.contains(secret));
        let expected = format!("{}\r\n", crate::cli::ui::term::crlf(&redacted));
        assert!(pipe.rendered().contains(&expected), "{:?}", pipe.rendered());
        assert!(!pipe.rendered().contains('\u{1b}'));
        assert!(!terminal.rendered().contains(&expected));
        assert!(terminal.rendered().contains('\u{1b}'));
        screen.stream_words("retained preview ").unwrap();
        screen.stream_words("completed reply").unwrap();
        screen.keep_the_stream().unwrap();
        assert_eq!(pipe.rendered().matches("retained preview completed reply").count(), 1);
        let late = Arc::new(Collector { piped: true, ..Default::default() });
        rig.registry.attach_as(&id, 73, View::Rendered, late.clone() as Arc<dyn Sink>, 80, 24, Remedy::Command).unwrap();
        assert_eq!(late.rendered().matches(&expected).count(), 1);
        assert_eq!(late.rendered().matches("retained preview completed reply").count(), 1);
        assert!(!late.rendered().contains('\u{1b}'));
        assert!(!pipe.rendered().contains(secret) && !terminal.rendered().contains(secret) && !late.rendered().contains(secret));
        let late_terminal = Arc::new(Collector::default());
        rig.registry.attach_as(&id, 74, View::Rendered, late_terminal.clone() as Arc<dyn Sink>, 80, 24, Remedy::Command).unwrap();
        assert!(late_terminal.rendered().contains('\u{1b}'));
        assert!(!late_terminal.rendered().contains(&expected));
        assert!(!late_terminal.rendered().contains(secret));
    }

    #[test]
    fn terminal_capabilities_follow_real_attach_and_detach_without_replaying_frames() {
        if let Some(reason) = crate::enforcement::scratch_short_of(8 * 1024 * 1024) {
            crate::enforcement::stood_down("remote terminal registry", Some(&reason), "cargo test --lib -- daemon::registry::tests::terminal_ --nocapture");
            return;
        }
        use crate::cli::ui::screen::Io;
        let (rig, id, session, page, terminal) = a_page_driving_a_session_a_terminal_watches("terminal-capabilities");
        let mut io = SocketIo::new(session.clone());
        assert!(io.tty().is_interactive());
        assert!(io.streams_text());
        io.write_transient(b"\x1b[3Atransient-frame").unwrap();
        assert!(terminal.rendered().contains("transient-frame"));
        let pipe = Arc::new(Collector { piped: true, ..Default::default() });
        rig.registry.attach_as(&id, 72, View::Rendered, pipe.clone() as Arc<dyn Sink>, 80, 24, Remedy::Command).unwrap();
        assert!(io.tty().is_interactive());
        assert!(io.streams_text());
        assert!(!pipe.rendered().contains("transient-frame"));
        assert!(!pipe.rendered().contains('\x1b'));
        io.write(b"\x1b[31mordinary-body\x1b[0m").unwrap();
        assert!(pipe.rendered().contains("ordinary-body"));
        assert!(!pipe.rendered().contains('\x1b'));
        assert!(terminal.rendered().contains("\x1b[31mordinary-body"));
        io.write_transient(b"\x1b[2Asecond-frame").unwrap();
        assert!(!pipe.rendered().contains("second-frame"));
        assert!(terminal.rendered().contains("second-frame"));
        io.write_plain(b"retained-stream-body\r\n").unwrap();
        assert!(pipe.rendered().contains("retained-stream-body"));
        assert!(!terminal.rendered().contains("retained-stream-body"));
        *session.unanswered.lock().unwrap() = Some("terminal delivery ended".into());
        let blocked = io.write_plain(b"blocked-retained-body");
        *session.unanswered.lock().unwrap() = None;
        assert_eq!(blocked.unwrap_err().kind(), std::io::ErrorKind::BrokenPipe);
        assert!(!pipe.rendered().contains("blocked-retained-body"));
        Io::streamed_text(&mut io, "released-body", false);
        assert!(page.has(|frame| matches!(frame, ServerMessage::TextDelta { text, .. } if text == "released-body")));
        assert!(rig.registry.detach_client(&id, 72, "finished reading"));
        assert!(io.tty().is_interactive());
        let replay = Arc::new(Collector { piped: true, ..Default::default() });
        rig.registry.attach_as(&id, 73, View::Rendered, replay.clone() as Arc<dyn Sink>, 80, 24, Remedy::Command).unwrap();
        assert!(replay.rendered().contains("ordinary-body"));
        assert_eq!(replay.rendered().matches("retained-stream-body").count(), 1);
        assert!(!replay.rendered().contains("blocked-retained-body"));
        assert!(!replay.rendered().contains("transient-frame") && !replay.rendered().contains("second-frame"));
        assert!(!replay.rendered().contains('\x1b'));
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn terminal_plain_delivery_preserves_non_text_bytes() {
        if let Some(reason) = crate::enforcement::scratch_short_of(8 * 1024 * 1024) {
            crate::enforcement::stood_down("remote terminal registry", Some(&reason), "cargo test --lib -- daemon::registry::tests::terminal_ --nocapture");
            return;
        }
        use crate::cli::ui::screen::Io;
        let (rig, id, session, _, _) = a_page_driving_a_session_a_terminal_watches("terminal-bytes");
        let pipe = Arc::new(Collector { piped: true, ..Default::default() });
        rig.registry.attach_as(&id, 72, View::Rendered, pipe.clone() as Arc<dyn Sink>, 80, 24, Remedy::Command).unwrap();
        pipe.frames.lock().unwrap().clear();
        let bytes = [0xff, b'x', 0xfe];
        Io::write(&mut SocketIo::new(session), &bytes).unwrap();
        let captured: Vec<u8> = pipe.frames.lock().unwrap().iter().filter_map(|frame| match frame { ServerMessage::Output { bytes, .. } => Some(bytes.clone()), _ => None }).flatten().collect();
        assert_eq!(captured, bytes);
        let replay = Arc::new(Collector { piped: true, ..Default::default() });
        rig.registry.attach_as(&id, 73, View::Rendered, replay.clone() as Arc<dyn Sink>, 80, 24, Remedy::Command).unwrap();
        assert!(replay.frames.lock().unwrap().iter().any(|frame| matches!(frame, ServerMessage::Output { bytes: shown, .. } if shown.windows(bytes.len()).any(|window| window == bytes))));
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn released_text_deltas_and_resets_reach_only_the_sessions_event_client() {
        let (rig, id, session, page, terminal) = a_page_driving_a_session_a_terminal_watches("text-delta");
        let mut io = SocketIo::new(session);
        crate::cli::ui::screen::Io::streamed_text(&mut io, "Released words", false);
        crate::cli::ui::screen::Io::streamed_text(&mut io, "", true);
        let frames: Vec<_> = page.frames.lock().unwrap_or_else(|e| e.into_inner()).iter().map(ServerMessage::to_json).filter(|wire| wire["type"] == "text.delta").collect();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0]["session_id"], id);
        assert_eq!(frames[0]["text"], "Released words");
        assert_eq!(frames[0]["reset"], false);
        assert_eq!(frames[1]["reset"], true);
        assert!(matches!(ServerMessage::parse(&frames[0].to_string()).unwrap(), ServerMessage::TextDelta { reset: false, .. }));
        assert!(!terminal.frames.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|frame| matches!(frame, ServerMessage::TextDelta { .. })));
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn a_turn_stop_from_the_page_in_control_stops_the_turn_and_keeps_the_session() {
        let (rig, id, session, page, terminal) = a_page_driving_a_session_a_terminal_watches("turnstop");
        let page_id = rig.registry.interactive_client_id(&id).expect("the page holds control");
        session.set_state(crate::session::state::State::Running);
        rig.registry.stop_the_turn(&id, page_id).unwrap();
        assert!(session.killed.load(Ordering::SeqCst), "the stop did not stop the running turn");
        assert!(session.turn_cancel.load(Ordering::SeqCst), "the stop of one turn was taken as a kill of the whole session");
        assert!(notices(&terminal).iter().any(|said| said.contains("stopped this turn")), "the watching terminal is not told the turn was stopped");
        assert!(notices(&page).is_empty(), "the page that stopped the turn is told twice: in its reply and in a notice");
        assert!(terminal.frames.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|frame| {
            let wire = frame.to_json();
            wire["type"] == "notice" && wire["session_id"] == id && wire["message"].as_str().is_some_and(|said| said.contains("stopped this turn"))
        }), "a turn stop notice lost its session on the wire");
        crate::cli::ui::screen::Io::ctrl_c_stops_the_turn(&mut SocketIo::new(Arc::clone(&session)), false);
        assert!(!session.killed.load(Ordering::SeqCst), "the stop outlived the turn it stopped");
        assert!(!session.state().is_terminal() && rig.registry.require_input_open(&id).is_ok(), "stopping a turn ended the session");
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn a_turn_stop_is_refused_to_a_watcher_a_stranger_and_an_idle_session() {
        let (rig, id, session, _page, _terminal) = a_page_driving_a_session_a_terminal_watches("turnstoprefused");
        session.set_state(crate::session::state::State::Running);
        let watcher = rig.registry.stop_the_turn(&id, 71).unwrap_err();
        assert!(watcher.contains("Another client is in control"), "{watcher}");
        let stranger = rig.registry.stop_the_turn(&id, 9_999).unwrap_err();
        assert!(stranger.contains("not watching"), "{stranger}");
        assert!(!session.killed.load(Ordering::SeqCst), "a refused stop still stopped the turn");
        let page_id = rig.registry.interactive_client_id(&id).expect("the page holds control");
        session.set_state(crate::session::state::State::WaitingUserInput);
        let idle = rig.registry.stop_the_turn(&id, page_id).unwrap_err();
        assert!(idle.contains("nothing to stop"), "{idle}");
        assert!(!session.killed.load(Ordering::SeqCst), "a stop with no turn running left a stop standing for the next one");
        for refused in [watcher, stranger, idle] {
            assert_eq!(refused.lines().count(), 1, "a refusal is one plain line: {refused}");
        }
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn taking_control_moves_the_role_and_enter_in_the_terminal_takes_it_back() {
        let rig = rig("takecontrol");
        let terminal = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, terminal.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.input_waiting.load(Ordering::SeqCst), "the first prompt");
        let terminal_id = rig.registry.first_client_id(&id).expect("the terminal");
        let page = Arc::new(Collector { page: true, ..Default::default() });
        assert_eq!(rig.registry.attach_as(&id, 72, View::Events, page.clone() as Arc<dyn Sink>, 80, 24, Remedy::Command).unwrap(), Role::ReadOnly);
        assert_eq!(rig.registry.status(&id).unwrap()["in_control"], "terminal");

        rig.registry.take_control(&id, 72).unwrap();
        assert_eq!(rig.registry.interactive_client_id(&id), Some(72), "the page asked for control and did not get it");
        assert_eq!(last_role(&page), Some(Role::Interactive), "the page is not told it now holds control");
        assert_eq!(last_role(&terminal), Some(Role::ReadOnly), "the terminal is not told it now only watches");
        assert!(notices(&terminal).iter().any(|said| said == "The dashboard took control of this session. Press Enter here to take it back."), "{:?}", notices(&terminal));
        assert_eq!(rig.registry.status(&id).unwrap()["in_control"], "browser");
        assert!(rig.registry.input(&id, terminal_id, "typed in the terminal").is_err(), "the terminal still sends input after control was taken");

        let received = rig.registry.input_received(&id);
        rig.registry.keys(&id, terminal_id, b"x").unwrap();
        assert_eq!(rig.registry.interactive_client_id(&id), Some(72), "a key other than Enter took control back");
        assert_eq!(rig.registry.input_received(&id), received, "a key typed in a terminal that lost control reached the session");

        rig.registry.keys(&id, terminal_id, b"\r").unwrap();
        assert_eq!(rig.registry.interactive_client_id(&id), Some(terminal_id), "Enter in the terminal did not take control back");
        assert_eq!(last_role(&page), Some(Role::ReadOnly), "the page is not told it now only watches");
        assert!(notices(&page).iter().any(|said| said == "A terminal took control of this session."), "{:?}", notices(&page));
        assert_eq!(rig.registry.input_received(&id), received, "the Enter that took control back was also sent as input");
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn taking_control_is_refused_below_write_and_to_a_client_not_watching() {
        let (rig, id, _session, _page, _terminal) = a_page_driving_a_session_a_terminal_watches("takerefused");
        let page_id = rig.registry.interactive_client_id(&id).expect("the page holds control");
        let tablet = Arc::new(Collector { device: Some("d_tablet".into()), ..Default::default() });
        assert_eq!(rig.registry.attach_as(&id, 73, View::Events, tablet.clone() as Arc<dyn Sink>, 80, 24, Remedy::Command).unwrap(), Role::ReadOnly);
        let below = rig.registry.take_control(&id, 73).unwrap_err();
        assert!(below.contains("can only watch"), "{below}");
        let stranger = rig.registry.take_control(&id, 9_999).unwrap_err();
        assert!(stranger.contains("not watching"), "{stranger}");
        assert_eq!(rig.registry.interactive_client_id(&id), Some(page_id), "a refused take still moved control");
        assert_eq!(last_role(&tablet), Some(Role::ReadOnly));
        rig.registry.take_control(&id, 71).unwrap();
        assert_eq!(rig.registry.interactive_client_id(&id), Some(71), "the control failed: a terminal at Write could not take control");
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn ctrl_c_in_the_starting_terminal_takes_control_back_from_the_page_and_stops_the_turn() {
        let rig = rig("ctrlcbehindpage");
        let terminal = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, terminal.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.input_waiting.load(Ordering::SeqCst), "the first prompt");
        let terminal_id = rig.registry.first_client_id(&id).expect("the terminal");
        rig.registry.starting_terminal(&id, terminal_id);
        let page = Arc::new(Collector { page: true, ..Default::default() });
        rig.registry.attach_as(&id, 76, View::Events, page.clone() as Arc<dyn Sink>, 80, 24, Remedy::Command).unwrap();
        let watcher = Arc::new(Collector::default());
        rig.registry.attach_as(&id, 77, View::Rendered, watcher.clone() as Arc<dyn Sink>, 100, 30, Remedy::Command).unwrap();
        rig.registry.take_control(&id, 76).unwrap();
        session.set_state(crate::session::state::State::Running);
        rig.registry.keys(&id, 77, INTERRUPT).unwrap();
        assert!(!session.killed.load(Ordering::SeqCst), "the control failed: Ctrl-C in a terminal that only joined to watch stopped the turn");
        assert_eq!(rig.registry.interactive_client_id(&id), Some(76), "a watching terminal's Ctrl-C moved control");
        rig.registry.keys(&id, terminal_id, INTERRUPT).unwrap();
        assert!(session.killed.load(Ordering::SeqCst), "Ctrl-C in the terminal that started the session did not stop the turn while the page held control");
        assert_eq!(rig.registry.interactive_client_id(&id), Some(terminal_id), "the stopping terminal did not get control back");
        assert!(notices(&terminal).iter().any(|said| said.starts_with("Ctrl-C took control back to this terminal")), "{:?}", notices(&terminal));
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn the_surfaces_a_session_is_reached_through_name_each_client_and_who_holds_control() {
        let (rig, id, _session, _page, _terminal) = a_page_driving_a_session_a_terminal_watches("surfaces");
        let said = rig.registry.surfaces_of(&id);
        assert_eq!(said, vec!["the dashboard in a web browser (in control)".to_string(), "a terminal on this machine (watching)".to_string()], "{said:?}");
        assert!(rig.registry.surfaces_of("s_none").is_empty());
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn a_program_holding_control_is_named_a_program_and_enter_in_a_terminal_leaves_it() {
        let rig = rig("programholds");
        let program = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Events, program.clone() as Arc<dyn Sink>, 80, 24)),
                None,
            )
            .unwrap();
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.input_waiting.load(Ordering::SeqCst), "the first prompt");
        let program_id = rig.registry.interactive_client_id(&id).expect("the program holds control");
        assert_eq!(rig.registry.status(&id).unwrap()["in_control"], "program", "a program driving a session is called a browser");
        let terminal = Arc::new(Collector::default());
        assert_eq!(rig.registry.attach_as(&id, 75, View::Rendered, terminal.clone() as Arc<dyn Sink>, 100, 30, Remedy::Command).unwrap(), Role::ReadOnly);
        assert!(!notices(&terminal).iter().any(|said| said.contains("dashboard") || said.contains("Press Enter")), "a terminal is told a program is the dashboard, or offered its control on Enter: {:?}", notices(&terminal));
        rig.registry.keys(&id, 75, b"\r").unwrap();
        assert_eq!(rig.registry.interactive_client_id(&id), Some(program_id), "Enter in a watching terminal took control from the program driving the session");
        rig.registry.keys(&id, 75, b"x").unwrap();
        assert!(notices(&terminal).iter().any(|said| said.contains("a program on this machine")), "the terminal is not told what holds control: {:?}", notices(&terminal));
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn a_terminal_that_attaches_behind_the_page_is_offered_control_on_enter() {
        let (rig, id, _session, page, terminal) = a_page_driving_a_session_a_terminal_watches("attachbehind");
        assert!(notices(&terminal).iter().any(|said| said == "The dashboard is in control of this session. Press Enter here to take control."), "{:?}", notices(&terminal));
        rig.registry.keys(&id, 71, b"\r").unwrap();
        assert_eq!(rig.registry.interactive_client_id(&id), Some(71), "Enter in a terminal offered control did not take it");
        assert_eq!(last_role(&page), Some(Role::ReadOnly));
        let second = Arc::new(Collector::default());
        assert_eq!(rig.registry.attach_as(&id, 74, View::Rendered, second.clone() as Arc<dyn Sink>, 100, 30, Remedy::Command).unwrap(), Role::ReadOnly);
        assert!(notices(&second).is_empty(), "a terminal behind another terminal is offered control it was never offered before: {:?}", notices(&second));
        rig.registry.end(&id).unwrap();
    }

    fn a_turn_stopped_by_ctrl_c_in_its_starting_terminal(tag: &str) -> (Rig, String, Arc<Session>) {
        let rig = rig(tag);
        let sink = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, sink.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| sink.rendered().contains("RESOLUTE"), "the header");
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.input_waiting.load(Ordering::SeqCst), "the first prompt");
        let client = rig.registry.first_client_id(&id).expect("the starting terminal");
        rig.registry.starting_terminal(&id, client);
        session.set_state(crate::session::state::State::Running);
        rig.registry.keys(&id, client, INTERRUPT).unwrap();
        assert!(session.killed.load(Ordering::SeqCst), "the control: Ctrl-C did not stop the running turn");
        (rig, id, session)
    }

    #[test]
    fn a_turn_stop_that_lands_between_turns_leaves_the_session_running() {
        let rig = rig("ctrlcbetween");
        let sink = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, sink.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        let session = rig.registry.get(&id).unwrap();
        session.ctrl_c_stops_this_turn(true);
        wait_for(
            || session.input_waiting.load(Ordering::SeqCst) || session.state().is_terminal(),
            "the session to reach its first prompt or end",
        );
        assert!(
            !session.state().is_terminal() && rig.registry.require_input_open(&id).is_ok(),
            "a Ctrl-C that stopped only a turn, landing before the next prompt, ended the whole session"
        );
        assert!(!session.killed.load(Ordering::SeqCst), "the turn's stop was left standing as a kill");
    }

    #[test]
    fn ctrl_c_in_a_queued_sessions_starting_terminal_leaves_its_place_in_the_queue() {
        let rig = rig("ctrlcqueued");
        let sink = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, sink.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| sink.rendered().contains("RESOLUTE"), "the header");
        let session = rig.registry.get(&id).unwrap();
        let client = rig.registry.first_client_id(&id).expect("the starting terminal");
        rig.registry.starting_terminal(&id, client);
        session.set_state(crate::session::state::State::Queued);
        rig.registry.keys(&id, client, INTERRUPT).unwrap();
        assert!(
            !session.killed.load(Ordering::SeqCst),
            "Ctrl-C in a queued session's terminal withdrew the session while telling the terminal it remains"
        );
        assert!(
            sink.has(|frame| matches!(frame, ServerMessage::Closed { reason, .. } if reason.contains("keeps its place in the queue"))),
            "the terminal a Ctrl-C let go is not told the session keeps its place"
        );
    }

    #[test]
    fn ctrl_c_in_the_starting_terminal_stops_the_next_turn_too() {
        let (rig, id, session) = a_turn_stopped_by_ctrl_c_in_its_starting_terminal("ctrlcagain");
        let client = rig.registry.first_client_id(&id).expect("the starting terminal");
        crate::cli::ui::screen::Io::ctrl_c_stops_the_turn(&mut SocketIo::new(Arc::clone(&session)), true);
        assert!(!session.killed.load(Ordering::SeqCst), "the control failed: the stopped turn was not over");
        session.set_state(crate::session::state::State::Running);
        rig.registry.keys(&id, client, INTERRUPT).unwrap();
        assert!(
            session.killed.load(Ordering::SeqCst),
            "Ctrl-C in the starting terminal stopped one turn and then only disconnected the terminal, leaving the next turn running"
        );
        assert!(rig.registry.first_client_id(&id).is_some(), "the starting terminal was disconnected by a Ctrl-C meant to stop a turn");
    }

    #[test]
    fn a_session_whose_turn_a_ctrl_c_stopped_can_still_ask_for_permission() {
        let (rig, id, _session) = a_turn_stopped_by_ctrl_c_in_its_starting_terminal("ctrlcasks");
        let broker = rig.registry.broker().clone();
        let asking_id = id.clone();
        let asked = std::thread::spawn(move || {
            broker.request(super::super::perm::Pending { needs_user_password: false,
                session_id: asking_id,
                call_id: "after-ctrl-c".into(),
                tool: "Write".into(),
                summary: "notes.txt".into(),
                whole: "notes.txt".into(),
                classification: "write".into(),
                sandbox: "./notes.txt".into(),
                grant_scope: String::new(),
                folder_scope: String::new(),
                facts: vec!["Write  ./notes.txt".into()],
                details: Vec::new(),
                kind: "single".into(),
                heading: String::new(),
                confirm: false,
                answer: None,
                operator: None,
                reach: None,
            })
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !rig.registry.broker().is_waiting(&id) && !asked.is_finished() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let asking = rig.registry.broker().is_waiting(&id);
        rig.registry.broker().withdraw_the_question(&id, &rig.registry.broker().question_for_call(&id, "after-ctrl-c"), "the test is done");
        let _ = asked.join();
        assert!(asking, "after a Ctrl-C stopped one turn, the session's next permission question was refused before anyone was asked");
    }

    #[test]
    fn a_ctrl_c_that_arrived_between_turns_does_not_cancel_the_next_one() {
        let (_rig, _id, session) = a_turn_stopped_by_ctrl_c_in_its_starting_terminal("ctrlcbetween");
        crate::cli::ui::screen::Io::ctrl_c_stops_the_turn(&mut SocketIo::new(Arc::clone(&session)), true);
        assert!(
            !session.killed.load(Ordering::SeqCst),
            "a Ctrl-C meant for a turn that had already ended stopped the next turn before it began"
        );
    }

    #[test]
    fn a_kill_holds_when_the_next_turn_begins() {
        let (_rig, _id, session) = a_turn_stopped_by_ctrl_c_in_its_starting_terminal("killbetween");
        session.stop_for_good();
        crate::cli::ui::screen::Io::ctrl_c_stops_the_turn(&mut SocketIo::new(Arc::clone(&session)), true);
        assert!(session.killed.load(Ordering::SeqCst), "the start of a turn took back a kill");
    }

    #[test]
    fn a_shutdown_after_a_ctrl_c_still_stops_the_session_when_the_turn_ends() {
        let (rig, _id, session) = a_turn_stopped_by_ctrl_c_in_its_starting_terminal("ctrlcshutdown");
        rig.registry.notify_shutdown();
        rig.registry.detach_remaining();
        crate::cli::ui::screen::Io::ctrl_c_stops_the_turn(&mut SocketIo::new(Arc::clone(&session)), false);
        assert!(
            session.killed.load(Ordering::SeqCst),
            "the end of the turn Ctrl-C stopped took back the stop the shutdown gave, so the session runs on"
        );
    }

    #[test]
    fn closing_a_masked_question_drops_only_the_secret_it_was_sent() {
        let secret = typed_line("hunter2-secret");
        let mut input = Input::default();
        input.extend_identified(b"typed ahead\r", "operator".into(), "before".into());
        input.extend_identified(&secret, "operator".into(), "secret".into());
        input.extend_identified(b"/end\r", "operator".into(), "after".into());
        input.secret_answer = Some(secret);
        input.drop_the_unread_secret();
        let left: Vec<u8> = input.queue.iter().copied().collect();
        assert_eq!(input.identities.iter().map(|(_, id)| id.as_str()).collect::<Vec<_>>(), vec!["before", "after"]);
        assert_eq!(left, b"typed ahead\r/end\r".to_vec(), "closing the question dropped more than the secret, or not the secret");
        input.drop_the_unread_secret();
        assert_eq!(input.queue.len(), left.len(), "a second close dropped something with no secret outstanding");
    }

    #[test]
    fn a_secret_a_masked_question_never_read_is_not_kept_as_a_message() {
        let rig = rig("secretleft");
        let sink = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, sink.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| sink.rendered().contains("RESOLUTE"), "the header");
        let session = rig.registry.get(&id).unwrap();
        let client = rig.registry.first_client_id(&id).expect("the starting terminal");
        let mut io = SocketIo::new(Arc::clone(&session));
        crate::cli::ui::screen::Io::asking_for_a_secret(&mut io, true);
        crate::cli::ui::screen::Io::asking(&mut io, true);
        let waiting = (0..20).any(|_| {
            if rig.registry.answer_the_open_question(&id, client, "hunter2-secret", true, None).is_err() {
                return false;
            }
            !session.input.lock().unwrap().queue.is_empty()
        });
        assert!(waiting, "the control: the answer never waited in the session's queue");
        crate::cli::ui::screen::Io::asking(&mut io, false);
        crate::cli::ui::screen::Io::asking_for_a_secret(&mut io, false);
        let left: Vec<u8> = session.input.lock().unwrap().queue.iter().copied().collect();
        assert!(
            !String::from_utf8_lossy(&left).contains("hunter2-secret"),
            "a secret answered after its masked question stopped reading was kept, and would reach the model as the next message"
        );

    }

    #[test]
    fn a_shutdown_does_not_relabel_a_session_already_killed_as_detached() {
        let rig = rig("killedthenshutdown");
        let sink = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, sink.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| sink.rendered().contains("RESOLUTE"), "the header");
        let session = rig.registry.get(&id).unwrap();
        session.stop_for_good();
        session.set_state(crate::session::state::State::Killed);
        assert!(!session.finished.load(Ordering::SeqCst), "the control: the worker finished before the shutdown, so this measures nothing");
        rig.registry.notify_shutdown();
        rig.registry.detach_remaining();
        assert!(
            !session.shutdown_detached.load(Ordering::SeqCst),
            "a session a kill had already stopped was marked as left for the shutdown, so it is recorded detached and comes back after a restart"
        );
    }

    #[test]
    fn shutdown_detaches_a_live_session_rather_than_completing_it() {
        let rig = rig("shutdown");
        let sink = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, sink.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| sink.rendered().contains("RESOLUTE"), "the header");

        let held_session = rig.registry.get(&id).unwrap();
        rig.registry.notify_shutdown();
        let detached = rig.registry.detach_remaining();
        assert_eq!(detached.len(), 1);
        assert_eq!(detached[0].id, id);
        assert_eq!(detached[0].reason, DetachReason::Shutdown);
        assert!(held_session.killed.load(Ordering::SeqCst), "shutdown did not cancel the provider request");

        let err = rig
            .registry
            .start(&rig.dir.join("proj").display().to_string(), None, None)
            .unwrap_err();
        assert!(err.contains("shutting down"), "{err}");
    }

    #[test]
    fn a_stopping_daemon_tells_a_session_so_in_words_and_sends_no_state_a_page_cannot_read() {
        let rig = rig("shutdownwords");
        let sink = Arc::new(Collector::default());
        rig.registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, sink.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| sink.rendered().contains("RESOLUTE"), "the header");
        rig.registry.notify_shutdown();
        let unreadable: Vec<String> = sink
            .frames
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter_map(|frame| match frame {
                ServerMessage::State { state, .. } if crate::session::state::State::parse(state).is_none() => Some(state.clone()),
                _ => None,
            })
            .collect();
        assert!(unreadable.is_empty(), "a stopping daemon sent session states no reader accepts: {unreadable:?}");
        assert!(
            sink.has(|frame| matches!(frame, ServerMessage::Said { text, .. } if text == SHUTTING_DOWN_SAID)),
            "a stopping daemon did not tell its sessions' clients that it is stopping"
        );
        rig.registry.detach_remaining();
    }

    #[test]
    fn ending_a_session_whose_daemon_is_gone_names_resume_and_kill() {
        let rig = rig("enddetached");
        let sink = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, sink.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| sink.rendered().contains("RESOLUTE"), "the header");

        rig.registry.notify_shutdown();
        assert_eq!(rig.registry.detach_remaining().len(), 1);

        let next = Registry::new(rig.dir.join("home"), Broker::new());
        let refusal = next.end(&id).unwrap_err();
        assert!(
            refusal.contains(&format!("resolute resume {id}"))
                && refusal.contains(&format!("resolute kill {id}")),
            "the refusal must name both `resolute resume {id}` and `resolute kill \
             {id}`, because those are the two commands that act on it: {refusal}"
        );
    }

    #[test]
    fn a_question_goes_to_the_device_that_holds_the_session_and_moves_only_when_it_must() {
        let open = vec!["phone".to_string(), "tablet".to_string()];
        let recent = vec!["laptop".to_string(), "tablet".to_string(), "phone".to_string()];
        let phone = json!({"kind": "device", "id": "phone"});
        let laptop = json!({"kind": "device", "id": "laptop"});
        let machine = json!({"kind": "machine"});
        let asked = |wanted: Option<&str>, device: Option<&str>| Asked { wanted: wanted.map(str::to_string), device: device.map(str::to_string) };
        assert_eq!(who_is_asked(Some(&phone), None, true, &open, &recent), asked(Some("phone"), Some("phone")), "the holder with a page open was passed over");
        assert_eq!(who_is_asked(Some(&laptop), None, true, &open, &recent), asked(Some("laptop"), Some("tablet")), "an offline holder's question did not move to the most recently active device with a page open");
        assert_eq!(who_is_asked(Some(&machine), None, true, &open, &recent), asked(None, None), "a session this machine holds asked a device");
        assert_eq!(who_is_asked(Some(&machine), None, false, &open, &recent), asked(None, Some("tablet")), "a session this machine holds, with nobody at the machine, asked nobody");
        assert_eq!(who_is_asked(None, Some("phone"), true, &open, &recent), asked(Some("phone"), Some("phone")), "a session nobody holds did not ask the home device");
        assert_eq!(who_is_asked(None, None, true, &open, &recent), asked(None, None));
        assert_eq!(who_is_asked(Some(&laptop), None, true, &[], &recent), asked(Some("laptop"), None), "with no page open anywhere a device was named as asked");
        assert_eq!(where_it_moves(&asked(Some("tablet"), Some("tablet")), &open, &recent).as_deref(), Some("phone"), "an unanswered question did not move to the next device");
        assert_eq!(where_it_moves(&asked(Some("laptop"), Some("tablet")), &open, &recent), None, "a question that already moved when it was raised moved a second time");
        assert_eq!(where_it_moves(&asked(Some("phone"), Some("phone")), &["phone".to_string()], &recent), None, "a question moved back to the device it was already on");
    }

    fn a_device_sink(device: &str) -> Arc<Collector> {
        Arc::new(Collector { device: Some(device.to_string()), ..Collector::default() })
    }

    fn paired(home: &std::path::Path, label: &str) -> String {
        if !crate::daemon::credentials::is_set(home) { crate::daemon::credentials::set_a_one_round_password(home); }
        let (_, code) = super::super::devices::ask_to_pair(home, label, "192.168.1.9").unwrap();
        super::super::devices::approve_code(home, &code, super::super::levels::Level::Write).unwrap();
        let listed = super::super::devices::the_devices(home).unwrap();
        listed["paired"].as_array().unwrap().iter().find(|row| row["label"] == label).unwrap()["id"].as_str().unwrap().to_string()
    }

    fn a_question(broker: Broker, session_id: String) -> std::thread::JoinHandle<super::super::perm::Outcome> {
        std::thread::spawn(move || {
            broker.request(super::super::perm::Pending { needs_user_password: false,
                session_id,
                call_id: "c1".into(),
                tool: "Bash".into(),
                summary: "rm -rf build/".into(),
                whole: "rm -rf build/".into(),
                classification: "write".into(),
                sandbox: String::new(),
                grant_scope: String::new(),
                folder_scope: String::new(),
                facts: Vec::new(),
                details: Vec::new(),
                kind: "single".into(),
                heading: String::new(),
                confirm: false,
                answer: None,
                operator: None,
                reach: None,
            })
        })
    }

    fn asked(sink: &Collector) -> bool {
        sink.has(|m| matches!(m, ServerMessage::PermRequest { call_id, .. } if super::super::perm::asked_again_about(call_id, "c1")))
    }

    struct PausedAnnouncement {
        listener: TellTheClients,
        published: std::sync::mpsc::Sender<()>,
        proceed: Mutex<std::sync::mpsc::Receiver<()>>,
        delivered: std::sync::mpsc::Sender<()>,
    }

    impl super::super::perm::Announce for PausedAnnouncement {
        fn raised(&self, id: &str, message: &ServerMessage, by: Option<Instant>) {
            if matches!(message, ServerMessage::PermResolved { .. }) {
                self.listener.raised(id, message, by);
                return;
            }
            self.published.send(()).unwrap();
            self.proceed.lock().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
            self.listener.raised(id, message, by);
            self.delivered.send(()).unwrap();
        }
    }

    #[test]
    fn a_client_attaching_while_permission_is_raised_sees_each_request_once() {
        let rig = rig("permission-replay-race");
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let mut duplicates = Vec::new();
        for iteration in 0..32 {
            let (published, ready) = std::sync::mpsc::channel();
            let (proceed, resume) = std::sync::mpsc::channel();
            let (delivered, done) = std::sync::mpsc::channel();
            rig.registry.broker().announce_to(Arc::new(PausedAnnouncement {
                listener: TellTheClients { sessions: Arc::downgrade(&rig.registry.inner), home: rig.registry.home.clone(), moves_after: A_QUESTION_MOVES_AFTER },
                published, proceed: Mutex::new(resume), delivered,
            }));
            let request = a_question(rig.registry.broker().clone(), id.clone());
            ready.recv_timeout(Duration::from_secs(10)).unwrap();
            let question_id = rig.registry.broker().outstanding(&id)[0].call_id.clone();
            let sink = Arc::new(Collector::default());
            let client = rig.registry.next_client_id();
            rig.registry.attach_as(&id, client, View::Events, sink.clone(), 80, 24, Remedy::Command).unwrap();
            assert!(sink.has(|message| matches!(message, ServerMessage::PermRequest { call_id, .. } if call_id == &question_id)), "the pending request was not replayed");
            proceed.send(()).unwrap();
            done.recv_timeout(Duration::from_secs(10)).unwrap();
            rig.registry.decide(&id, &question_id, Answer::Once, "test operator", None, None).unwrap();
            request.join().unwrap();
            let count = sink.frames.lock().unwrap().iter().filter(|frame| matches!(frame, ServerMessage::PermRequest { call_id, .. } if call_id == &question_id)).count();
            if count != 1 { duplicates.push((iteration, count)); }
            rig.registry.detach_client(&id, client, "test finished");
        }
        rig.registry.end(&id).unwrap();
        eprintln!("32 controlled permission-publication/attach overlaps; duplicate requests: {}", duplicates.len());
        assert!(duplicates.is_empty(), "replay and live publication both sent the same request: {duplicates:?}");
    }

    #[test]
    fn a_page_watching_a_session_is_asked_only_while_it_can_be_asked() {
        let rig = rig("page-held-off");
        let home = rig.dir.join("home");
        let phone = paired(&home, "Phone");
        let machine = Arc::new(Collector::default());
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), Some((View::Events, machine.clone() as Arc<dyn Sink>, 100, 30)), None).unwrap();
        rig.registry.now_held_by(&id, json!({"kind": "machine"}));
        let askable = super::super::browser::BrowserSink::a_page_of(&phone);
        let held_off = super::super::browser::BrowserSink::a_page_of("a-device-that-is-not-paired");
        rig.registry.attach(&id, View::Events, askable.clone() as Arc<dyn Sink>, 100, 30).unwrap();
        rig.registry.attach(&id, View::Events, held_off.clone() as Arc<dyn Sink>, 100, 30).unwrap();
        let question = a_question(rig.registry.broker().clone(), id.clone());
        wait_for(|| asked(&machine), "the machine to be asked");
        assert!(heard_on(&askable.outbox, "perm.request"), "the control failed: a watching page that can be asked was not asked");
        assert!(!heard_on(&held_off.outbox, "perm.request"), "a page attached to the session that cannot be asked (its device is not approved) was shown the question");
        rig.registry.decide(&id, &rig.registry.broker().question_for_call(&id, "c1"), Answer::Once, "machine", None, None).unwrap();
        question.join().unwrap();
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn a_question_reaches_the_holders_device_and_the_machine_and_no_other_device() {
        let rig = rig("asks-the-holder");
        let home = rig.dir.join("home");
        let phone = paired(&home, "Phone");
        let tablet = paired(&home, "Tablet");
        let machine = Arc::new(Collector::default());
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), Some((View::Events, machine.clone() as Arc<dyn Sink>, 100, 30)), None).unwrap();
        let on_the_phone = a_device_sink(&phone);
        let on_the_tablet = a_device_sink(&tablet);
        rig.registry.attach(&id, View::Events, on_the_phone.clone() as Arc<dyn Sink>, 100, 30).unwrap();
        rig.registry.attach(&id, View::Events, on_the_tablet.clone() as Arc<dyn Sink>, 100, 30).unwrap();
        let phone_page = Arc::new(super::super::browser::Outbox::default());
        phone_page.belongs_to(&phone);
        rig.registry.watch_page_list(&phone_page);
        rig.registry.now_held_by(&id, json!({"kind": "device", "id": phone, "label": "Phone"}));
        let question = a_question(rig.registry.broker().clone(), id.clone());
        wait_for(|| asked(&on_the_phone), "the holder's device to be asked");
        assert!(asked(&machine), "the machine itself was not asked");
        assert!(!asked(&on_the_tablet), "a device that does not hold the session was asked too");
        let late_tablet = a_device_sink(&tablet);
        rig.registry.attach(&id, View::Events, late_tablet.clone() as Arc<dyn Sink>, 100, 30).unwrap();
        assert!(!asked(&late_tablet), "a device that attached later was shown a question meant for another");
        let late_phone = a_device_sink(&phone);
        rig.registry.attach(&id, View::Events, late_phone.clone() as Arc<dyn Sink>, 100, 30).unwrap();
        assert!(asked(&late_phone), "the holder's device, attaching again, was not shown its own question");
        rig.registry.decide(&id, &rig.registry.broker().question_for_call(&id, "c1"), Answer::Once, "phone", None, None).unwrap();
        question.join().unwrap();
        rig.registry.end(&id).unwrap();
    }

    fn a_page_of(registry: &Registry, device: &str) -> Arc<super::super::browser::Outbox> {
        let page = Arc::new(super::super::browser::Outbox::default());
        page.belongs_to(device);
        registry.watch_page_list(&page);
        page
    }

    fn heard_on(page: &super::super::browser::Outbox, kind: &str) -> bool {
        let mut lines = Vec::new();
        while let Some(line) = page.take_line(Duration::from_millis(1)).filter(|line| !line.is_empty()) {
            lines.push(line);
        }
        lines.iter().any(|line| line.contains(kind))
    }

    #[test]
    fn a_question_reaches_someone_who_can_answer_it_and_is_taken_back_when_answered() {
        let rig = rig("asks-who-can-answer");
        let home = rig.dir.join("home");
        let phone = paired(&home, "Phone");
        let tablet = paired(&home, "Tablet");
        let project = rig.dir.join("proj").display().to_string();

        let moved = rig.registry.start(&project, None, None).unwrap();
        rig.registry.now_held_by(&moved, json!({"kind": "device", "id": phone, "label": "Phone"}));
        let tablet_page = a_page_of(&rig.registry, &tablet);
        let question = a_question(rig.registry.broker().clone(), moved.clone());
        wait_for(|| rig.registry.broker().is_waiting(&moved), "the question to be raised");
        assert!(heard_on(&tablet_page, "perm.request"), "the holder's page was closed and the question did not reach the device that had one open");
        rig.registry.decide(&moved, &rig.registry.broker().question_for_call(&moved, "c1"), Answer::Once, "tablet", None, None).unwrap();
        question.join().unwrap();
        assert!(heard_on(&tablet_page, "perm.resolved"), "a page that was shown a question it had not opened was never told it was answered");
        rig.registry.end(&moved).unwrap();
        drop(tablet_page);

        for holder in [json!({"kind": "device", "id": phone, "label": "Phone"}), json!({"kind": "machine"})] {
            let nobody = rig.registry.start(&project, None, None).unwrap();
            rig.registry.now_held_by(&nobody, holder.clone());
            let question = a_question(rig.registry.broker().clone(), nobody.clone());
            wait_for(|| rig.registry.broker().is_waiting(&nobody), "the question to be raised");
            let back = a_device_sink(&phone);
            rig.registry.attach(&nobody, View::Events, back.clone() as Arc<dyn Sink>, 100, 30).unwrap();
            assert!(asked(&back), "a question nobody could hear was kept from the first device to open the session: held by {holder}");
            rig.registry.decide(&nobody, &rig.registry.broker().question_for_call(&nobody, "c1"), Answer::Once, "phone", None, None).unwrap();
            question.join().unwrap();
            rig.registry.end(&nobody).unwrap();
        }

        let watching = rig.registry.start(&project, None, None).unwrap();
        rig.registry.now_held_by(&watching, json!({"kind": "device", "id": tablet, "label": "Tablet"}));
        super::super::devices::set_level(&home, &tablet, super::super::levels::Level::Read).unwrap();
        let read_page = a_page_of(&rig.registry, &tablet);
        let question = a_question(rig.registry.broker().clone(), watching.clone());
        wait_for(|| rig.registry.broker().is_waiting(&watching), "the question to be raised");
        assert!(heard_on(&read_page, "perm.request"), "a legacy read device lost its approved ability to answer");
        rig.registry.decide(&watching, &rig.registry.broker().question_for_call(&watching, "c1"), Answer::Once, "phone", None, None).unwrap();
        question.join().unwrap();
        rig.registry.end(&watching).unwrap();
        drop(read_page);

        super::super::devices::set_level(&home, &tablet, super::super::levels::Level::Write).unwrap();
        let scripted = rig.registry.start(&project, Some((View::Events, Arc::new(Collector { not_a_person: true, ..Collector::default() }) as Arc<dyn Sink>, 100, 30)), None).unwrap();
        rig.registry.now_held_by(&scripted, json!({"kind": "machine"}));
        let tablet_page = a_page_of(&rig.registry, &tablet);
        let question = a_question(rig.registry.broker().clone(), scripted.clone());
        wait_for(|| rig.registry.broker().is_waiting(&scripted), "the question to be raised");
        assert!(heard_on(&tablet_page, "perm.request"), "a client that is no person was taken for somebody at the machine, so nobody was asked");
        rig.registry.decide(&scripted, &rig.registry.broker().question_for_call(&scripted, "c1"), Answer::Once, "tablet", None, None).unwrap();
        question.join().unwrap();
        rig.registry.end(&scripted).unwrap();
    }

    #[test]
    fn a_session_handed_to_a_device_asks_that_device_next() {
        let rig = rig("hand-over");
        let home = rig.dir.join("home");
        let phone = paired(&home, "Phone");
        let tablet = paired(&home, "Tablet");
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        rig.registry.now_held_by(&id, json!({"kind": "device", "id": tablet, "label": "Tablet"}));
        let phone_page = a_page_of(&rig.registry, &phone);
        let tablet_page = a_page_of(&rig.registry, &tablet);
        assert_eq!(rig.registry.hand_to_a_device(&id, &phone).unwrap(), "Phone");
        assert_eq!(rig.registry.status(&id).unwrap()["held_by"]["id"], phone.as_str(), "the hand-over did not make the device the holder");
        assert!(heard_on(&phone_page, "sessions.changed"), "the pages were not told the session changed hands");
        let question = a_question(rig.registry.broker().clone(), id.clone());
        wait_for(|| rig.registry.broker().is_waiting(&id), "the question to be raised");
        assert!(heard_on(&phone_page, "perm.request"), "the device the session was handed to was not asked");
        assert!(!heard_on(&tablet_page, "perm.request"), "the device that handed the session over was still asked");
        rig.registry.decide(&id, &rig.registry.broker().question_for_call(&id, "c1"), Answer::Once, "phone", None, None).unwrap();
        question.join().unwrap();
        super::super::devices::set_level(&home, &tablet, super::super::levels::Level::Read).unwrap();
        assert!(rig.registry.hand_to_a_device(&id, &tablet).is_ok(), "a legacy read device could not receive a session after migration");
        assert!(rig.registry.hand_to_a_device(&id, "nobody").is_err());
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn an_unanswered_question_moves_once_to_the_next_device_with_a_page_open() {
        let rig = rig("question-moves");
        let home = rig.dir.join("home");
        let phone = paired(&home, "Phone");
        let tablet = paired(&home, "Tablet");
        super::super::device_record::append_an_entry(&home, &super::super::device_record::Entry { device: &tablet, label: "Tablet", level: "write", action: "input", session_id: None, outcome: "done", at_home: true }).unwrap();
        rig.registry.broker().announce_to(Arc::new(TellTheClients {
            sessions: Arc::downgrade(&rig.registry.inner),
            home: home.clone(),
            moves_after: Duration::from_millis(600),
        }));
        let id = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let on_the_phone = a_device_sink(&phone);
        rig.registry.attach(&id, View::Events, on_the_phone.clone() as Arc<dyn Sink>, 100, 30).unwrap();
        let phone_page = Arc::new(super::super::browser::Outbox::default());
        phone_page.belongs_to(&phone);
        let tablet_page = Arc::new(super::super::browser::Outbox::default());
        tablet_page.belongs_to(&tablet);
        rig.registry.watch_page_list(&phone_page);
        rig.registry.watch_page_list(&tablet_page);
        rig.registry.now_held_by(&id, json!({"kind": "device", "id": phone, "label": "Phone"}));
        let question = a_question(rig.registry.broker().clone(), id.clone());
        wait_for(|| asked(&on_the_phone), "the holder's device to be asked");
        let heard = |page: &super::super::browser::Outbox| {
            let mut lines = Vec::new();
            while let Some(line) = page.take_line(Duration::from_millis(1)).filter(|line| !line.is_empty()) {
                lines.push(line);
            }
            lines.iter().any(|line| line.contains("perm.request"))
        };
        assert!(!heard(&tablet_page), "the control: the question went to the next device before its window ran out");
        std::thread::sleep(Duration::from_millis(1200));
        assert!(heard(&tablet_page), "an unanswered question did not move to the next device with a page open");
        let late_tablet = a_device_sink(&tablet);
        rig.registry.attach(&id, View::Events, late_tablet.clone() as Arc<dyn Sink>, 100, 30).unwrap();
        assert!(asked(&late_tablet), "the device the question moved to was not shown it on opening the session");
        std::thread::sleep(Duration::from_millis(1200));
        assert!(!heard(&tablet_page) && !heard(&phone_page), "the question moved more than once");
        rig.registry.decide(&id, &rig.registry.broker().question_for_call(&id, "c1"), Answer::Once, "tablet", None, None).unwrap();
        question.join().unwrap();
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn a_permission_request_reaches_the_attached_client_and_the_answer_comes_back() {
        let rig = rig("permission");
        let sink = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, sink.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| sink.rendered().contains("RESOLUTE"), "the header");

        let broker = rig.registry.broker().clone();
        let asking_id = id.clone();
        let asked = std::thread::spawn(move || {
            broker.request(super::super::perm::Pending { needs_user_password: false,
                session_id: asking_id,
                call_id: "c1".into(),
                tool: "Bash".into(),
                summary: "rm -rf build/".into(),
                whole: "rm -rf build/".into(),
                classification: "write".into(),
                sandbox: "./build/**".into(),
                grant_scope: "Bash for this session".into(),
                folder_scope: String::new(),
                facts: vec!["Bash  rm -rf ./build".into()],
                details: Vec::new(),
                kind: "single".into(),
                heading: String::new(),
                confirm: false,
                answer: None,
                operator: None,
                reach: None,
            })
        });
        wait_for(
            || rig.registry.broker().is_waiting(&id),
            "the request to register",
        );

        wait_for(
            || {
                sink.has(
                    |m| matches!(m, ServerMessage::PermRequest { call_id, .. } if super::super::perm::asked_again_about(call_id, "c1")),
                )
            },
            "the client that was already attached to be told what is being asked for",
        );

        let late = Arc::new(Collector::default());
        rig.registry
            .attach(&id, View::Rendered, late.clone() as Arc<dyn Sink>, 100, 30)
            .unwrap();
        assert!(
            late.has(
                |m| matches!(m, ServerMessage::PermRequest { call_id, .. } if super::super::perm::asked_again_about(call_id, "c1"))
            ),
            "a late client was not shown the outstanding request"
        );

        let status = rig.registry.status(&id).unwrap();
        assert_eq!(status["waiting_permission"], json!(true));
        assert!(super::super::perm::asked_again_about(status["pending_call_id"].as_str().unwrap(), "c1"));
        assert_eq!(status["pending_tool"], json!("Bash"));

        rig.registry
            .decide(&id, &rig.registry.broker().question_for_call(&id, "c1"), Answer::Session, "owner", None, None)
            .unwrap();
        let outcome = asked.join().unwrap();
        assert_eq!(
            outcome,
            super::super::perm::Outcome::Decided {
                answer: Answer::Session,
                operator: "owner".into(),
                reason: None,
            }
        );
        assert!(
            sink.has(|m| matches!(m, ServerMessage::PermResolved { .. })),
            "clients were not told the request was resolved"
        );
        rig.registry.end(&id).unwrap();
    }

    fn a_running_session_with_terminal_meta(tag: &str) -> (Rig, String) {
        let rig = rig(tag);
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let policy = crate::storage::perms::Policy::default();
        let mut session = crate::session::live::LiveSession::start(&layout, policy, 4096, &rig.dir.join("proj").display().to_string(), "test/model", serde_json::Map::new(), None, None, None, None).unwrap();
        session.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        let id = session.id().to_string();
        drop(session);
        let mut meta = crate::session::Meta::read(&layout, &id).unwrap();
        meta.state = crate::session::state::State::Completed;
        meta.write(&layout, policy).unwrap();
        (rig, id)
    }

    #[test]
    fn crash_recovery_uses_the_log_when_meta_claims_the_session_ended() {
        let (rig, id) = a_running_session_with_terminal_meta("recovery-meta");
        assert_eq!(rig.registry.recover_crashed().iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), vec![id.as_str()], "stale metadata hid a crashed session");
    }

    #[test]
    fn a_resume_refusal_names_the_logged_state_rather_than_stale_meta() {
        let (rig, id) = a_running_session_with_terminal_meta("absent-meta");
        assert!(!matches!(rig.registry.absent_session(&id), Absent::Terminal { .. }), "stale metadata blocks taking up the session");
    }

    fn taking_up_a_finished_cache_uses_the_log(route: &str) {
        let rig = rig(&format!("cached-resume-{route}"));
        let (id, session) = finished_detached(&rig);
        session.set_state(crate::session::state::State::Completed);
        rig.registry.inner.sessions.lock().unwrap().insert(id.clone(), session);
        if route == "resume" {
            assert_eq!(rig.registry.resume_asked(&id, None, None, &Default::default()).unwrap(), id);
        } else {
            assert_eq!(rig.registry.attach_as(&id, 1, View::Events, Arc::new(Collector::default()), 80, 24, Remedy::Command).unwrap(), Role::Interactive);
        }
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn a_resume_uses_the_log_after_a_cached_worker_finished() {
        taking_up_a_finished_cache_uses_the_log("resume");
    }

    #[test]
    fn an_attach_uses_the_log_after_a_cached_worker_finished() {
        taking_up_a_finished_cache_uses_the_log("attach");
    }

    #[test]
    fn an_agents_project_board_sees_the_workers_this_daemon_is_running() {
        let rig = rig("project-live-tool");
        let project = rig.dir.join("proj").display().to_string();
        let home = rig.dir.join("home");
        crate::projects::identity::listed_as(&home, &std::fs::canonicalize(&project).unwrap()).unwrap();
        let id = rig.registry.start(&project, None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the worker session");
        let args = |value: serde_json::Value| value.as_object().cloned().unwrap();
        let goal = crate::tools::project::run(&home, &project, Some("lead"), &id, "c0", &args(serde_json::json!({"action": "add", "title": "Ship"}))).unwrap();
        let added = crate::tools::project::run(&home, &project, Some("lead"), &id, "c1", &args(serde_json::json!({"action": "add", "title": "Build", "parent": goal["card"], "checks": ["compiles"]}))).unwrap();
        let card = added["card"].as_str().unwrap().to_string();
        crate::tools::project::run(&home, &project, Some("lead"), &id, "c2", &args(serde_json::json!({"action": "assign", "card": card, "owner": {"kind": "agent", "name": "lead"}, "session_id": id}))).unwrap();
        let scope = WorkerRegistry::enter(rig.registry.clone());
        let seen = crate::tools::project::run(&home, &project, Some("lead"), &id, "c3", &args(serde_json::json!({"action": "board"})));
        drop(scope);
        let _ = rig.registry.kill(&id, true);
        let seen = serde_json::Value::Object(seen.unwrap());
        let column = seen["goals"].as_array().into_iter().flatten()
            .flat_map(|goal| std::iter::once(goal).chain(goal["cards"].as_array().into_iter().flatten()))
            .find(|held| held["id"] == card.as_str())
            .map(|held| held["column"].clone());
        assert_eq!(column, Some(serde_json::Value::from("doing")), "an agent's board put a card whose worker is running somewhere other than Doing: {seen}");
    }

    #[test]
    fn child_recovery_uses_the_log_when_meta_claims_it_ended() {
        let rig = rig("child-recovery-meta");
        let parent = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let owner = rig.registry.get(&parent).unwrap();
        wait_for(|| owner.state() == crate::session::state::State::WaitingUserInput, "the parent to await input");
        let scope = WorkerRegistry::enter(rig.registry.clone());
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let mut child = crate::session::live::LiveSession::start_child(&layout, Default::default(), 4096, &rig.dir.join("proj").display().to_string(), "test/model", &parent, &crate::session::subagent::SpawnParams::new("inspect"), serde_json::Map::new(), None).unwrap();
        let registered = ChildRegistration::current(&parent, &child).unwrap().unwrap();
        registered.observe(&mut child);
        child.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        let id = child.id().to_string();
        drop(child);
        let mut meta = crate::session::Meta::read(&layout, &id).unwrap();
        meta.state = crate::session::state::State::Completed;
        meta.write(&layout, Default::default()).unwrap();
        drop(registered);
        drop(scope);
        rig.registry.end(&parent).unwrap();
        let reading = crate::session::reading::of_session(&layout, &id).unwrap();
        assert_eq!(crate::session::replay_state(&reading.events), Some(crate::session::state::State::Failed), "stale metadata hid the orphaned child's unfinished log");
    }

    fn taking_up_terminal_meta_uses_the_log(route: &str) {
        let rig = rig(&format!("entry-meta-{route}"));
        let (id, _) = finished_detached(&rig);
        rig.registry.inner.sessions.lock().unwrap().remove(&id);
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let mut meta = crate::session::Meta::read(&layout, &id).unwrap();
        meta.state = crate::session::state::State::Completed;
        meta.project_path = rig.dir.join("wrong-project").display().to_string();
        meta.write(&layout, Default::default()).unwrap();
        if route == "resume" {
            assert_eq!(rig.registry.resume_asked(&id, None, None, &Default::default()).unwrap(), id);
        } else {
            assert_eq!(rig.registry.attach_as(&id, 1, View::Events, Arc::new(Collector::default()), 80, 24, Remedy::Command).unwrap(), Role::Interactive);
        }
        assert_eq!(rig.registry.get(&id).unwrap().project_path, rig.dir.join("proj").display().to_string());
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn a_resume_takes_up_the_log_when_meta_claims_it_ended() {
        taking_up_terminal_meta_uses_the_log("resume");
    }

    #[test]
    fn an_attach_takes_up_the_log_when_meta_claims_it_ended() {
        taking_up_terminal_meta_uses_the_log("attach");
    }

    #[test]
    fn a_detached_page_snapshot_does_not_replace_the_log_on_resume() {
        let rig = rig("snapshot");
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let policy = crate::storage::perms::Policy::default();
        let mut session = crate::session::live::LiveSession::start(&layout, policy, 4096, &rig.dir.join("proj").display().to_string(), "test/model", serde_json::Map::new(), None, None, None, None).unwrap();
        session.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        session.model_turn(Some("answered"), &[], "stop", None, None, false, 1).unwrap();
        session.detach(crate::session::state::Reason::OperatorInitiated).unwrap();
        let id = session.id().to_string();
        drop(session);
        std::fs::write(layout.session(&id).join("daemon_state.json"), serde_json::json!({"model":"stale/model", "turns":99,"fell_back_to":"stale/fallback", "model_said":"stale", "not_whole":true}).to_string()).unwrap();
        let row = rig.registry.detached_row(&id).unwrap();
        assert_eq!(row["model"], "test/model", "the page snapshot replaced the model in the log");
        assert_eq!(row["turns"], 1, "the page snapshot replaced the turns in the log");
        assert!(row["not_whole"].is_null(), "the page snapshot replaced the log's integrity: {row}");
    }

    #[test]
    fn crash_recovery_reports_a_newer_log_without_changing_it() {
        let rig = rig("newer-log-recovery");
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let policy = crate::storage::perms::Policy::from_config(None).unwrap();
        crate::storage::tree::ensure(&layout).unwrap();
        let mut ids = Vec::new();
        for _ in 0..2 {
            let mut session = crate::session::live::LiveSession::start(
                &layout, policy, 4096, &rig.dir.join("proj").display().to_string(),
                "test/model", serde_json::Map::new(), None, None, None, None,
            ).unwrap();
            session.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
            ids.push(session.id().to_string());
        }
        let mut future = crate::session::Meta::read(&layout, &ids[0]).unwrap();
        future.log_version = crate::session::SESSION_LOG_VERSION + 1;
        future.min_reader = crate::session::SESSION_LOG_VERSION + 1;
        future.write(&layout, policy).unwrap();
        let why = future.compatible().unwrap_err();
        let meta_before = std::fs::read(layout.session_meta(&ids[0])).unwrap();
        let events_before = std::fs::read(layout.session_events(&ids[0])).unwrap();
        let recovered = rig.registry.recover_crashed();
        assert_eq!(recovered.len(), 1, "only the compatible session should recover: {recovered:?}");
        assert_eq!(recovered[0].id, ids[1], "the compatible control did not recover");
        assert_eq!(crate::session::Meta::read(&layout, &ids[1]).unwrap().state,
            crate::session::state::State::Detached, "the control was not durably detached");
        assert_eq!(std::fs::read(layout.session_meta(&ids[0])).unwrap(), meta_before,
            "recovery changed incompatible metadata");
        assert_eq!(std::fs::read(layout.session_events(&ids[0])).unwrap(), events_before,
            "recovery changed the incompatible event log");
        let log = std::fs::read_to_string(layout.daemon_log()).unwrap_or_default();
        eprintln!("recovered={recovered:?} daemon_log={log}");
        let fault = format!("[error] Cannot record crash recovery for session {}: {why}", ids[0]);
        assert!(log.contains(&fault), "incompatible recovery skip was not recorded as a fault: {log:?}");
        assert!(log.contains("The session was not reported as recovered"),
            "the fault does not explain the recovery outcome: {log:?}");
        assert!(!log.contains(&format!("Cannot record crash recovery for session {}:", ids[1])),
            "the compatible control was reported as a recovery fault: {log:?}");
    }

    #[test]
    fn crash_recovery_settles_a_session_left_queued_or_before_it_began() {
        let rig = rig("recovery-queued");
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let policy = crate::storage::perms::Policy::from_config(None).unwrap();
        let _ = crate::storage::tree::ensure(&layout);
        let left = |queue: bool| {
            let mut session = crate::session::live::LiveSession::start(
                &layout,
                policy,
                4096,
                &rig.dir.join("proj").display().to_string(),
                "test/model",
                serde_json::Map::new(),
                None,
                None,
                None,
                None,
            )
            .unwrap();
            if queue {
                session
                    .transition(crate::session::state::State::Queued, crate::session::state::Reason::ResourceLimit)
                    .unwrap();
            }
            session.id().to_string()
        };
        let queued = left(true);
        let created = left(false);

        let recovered = rig.registry.recover_crashed();
        let ids: Vec<&str> = recovered.iter().map(|held| held.id.as_str()).collect();
        assert!(ids.contains(&queued.as_str()), "a session left queued was not settled at start: {recovered:?}");
        assert!(ids.contains(&created.as_str()), "a session left before it began was not settled at start: {recovered:?}");
        for id in [&queued, &created] {
            let meta = crate::session::Meta::read(&layout, id).expect("its meta");
            assert_eq!(meta.state, crate::session::state::State::Detached, "{id} still reads {}", meta.state.as_str());
        }
        let summary = super::super::sessions::recovery_summary(&recovered).unwrap();
        assert!(summary.contains(&queued) && summary.contains("resolute resume"), "the start does not say the queued session was settled: {summary}");
        assert!(rig.registry.recover_crashed().is_empty(), "a settled session was settled a second time");
    }

    #[test]
    fn crash_recovery_finds_a_session_left_running_and_marks_it_detached() {
        let rig = rig("recovery");
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let policy = crate::storage::perms::Policy::from_config(None).unwrap();
        let _ = crate::storage::tree::ensure(&layout);

        let mut orphan = crate::session::live::LiveSession::start(
            &layout,
            policy,
            4096,
            &rig.dir.join("proj").display().to_string(),
            "test/model",
            serde_json::Map::new(),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        orphan
            .transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated)
            .unwrap();
        let orphan_id = orphan.id().to_string();
        drop(orphan);

        let recovered = rig.registry.recover_crashed();
        assert_eq!(recovered.len(), 1, "{recovered:?}");
        assert_eq!(recovered[0].id, orphan_id);
        assert_eq!(recovered[0].reason, DetachReason::CrashRecovery);
        assert_eq!(rig.registry.detached_count(), 1);
        let status = rig.registry.what_the_daemon_is_doing();
        assert_eq!(status["detached_sessions"], 1, "`daemon status` does not count the recovered session: {status}");
        assert_eq!(status["sessions_by_state"]["detached"], 1, "{status}");

        let summary = super::super::sessions::recovery_summary(&recovered).unwrap();
        assert!(summary.contains(&orphan_id), "{summary}");
        assert!(summary.contains("resolute resume"), "{summary}");

        assert!(
            rig.registry.recover_crashed().is_empty(),
            "a recovered session was reported as crashed a second time"
        );

        let sink = Arc::new(Collector::default());
        rig.registry
            .attach(
                &orphan_id,
                View::Rendered,
                sink.clone() as Arc<dyn Sink>,
                100,
                30,
            )
            .expect("a recovered session is one an attach picks up");
        wait_for(
            || sink.rendered().contains("RESOLUTE"),
            "the recovered session the client attached to",
        );
        assert_eq!(
            rig.registry.detached_count(),
            0,
            "a session the daemon picked back up is still counted among the ones it \
             let go of, so what it reports about itself names the same session twice"
        );
        rig.registry.end(&orphan_id).unwrap();
    }

    #[test]
    fn ending_completes_and_killing_kills_rather_than_both_detaching() {
        let rig = rig("terminal");
        let project = rig.dir.join("proj").display().to_string();

        let ended = rig.registry.start(&project, None, None).unwrap();
        rig.registry.end(&ended).unwrap();
        wait_for(
            || rig.registry.get(&ended).is_none(),
            "the ended session to finish",
        );

        let killed = rig.registry.start(&project, None, None).unwrap();
        let handle = rig.registry.get(&killed).unwrap();
        rig.registry.kill(&killed, false).unwrap();
        wait_for(
            || handle.finished.load(Ordering::SeqCst),
            "the killed session to stop",
        );
        assert_eq!(
            handle.state(),
            crate::session::state::State::Killed,
            "a killed session did not end up killed"
        );

        let log = std::fs::read_to_string(
            rig.dir
                .join("home/sessions")
                .join(&killed)
                .join("events.jsonl"),
        )
        .expect("a killed session's log is preserved");
        assert!(
            log.contains(r#""to_state":"killed""#),
            "the record of a killed session says detached: {log}"
        );
        assert!(
            log.contains(r#""final_state":"killed""#),
            "cleanup must write session_end with final_state=killed: {log}"
        );
        let meta =
            crate::session::Meta::read(&crate::storage::Layout::at(rig.dir.join("home")), &killed)
                .expect("cleanup updates meta.json");
        assert_eq!(
            meta.state,
            crate::session::state::State::Killed,
            "meta.json disagreed with the log"
        );
    }

    #[test]
    fn the_session_cap_is_enforced_rather_than_only_configured() {
        let rig = rig("cap");
        let registry = Registry::with_limit(rig.dir.join("home"), Broker::new(), 3);
        let project = rig.dir.join("proj").display().to_string();

        let hold = || {
            Some((
                View::Rendered,
                Arc::new(Collector::default()) as Arc<dyn Sink>,
                100u16,
                30u16,
            ))
        };
        let one = registry.start(&project, hold(), None).unwrap();
        let two = registry.start(&project, hold(), None).unwrap();
        let three = registry.start(&project, hold(), None).unwrap();
        assert_eq!(registry.sessions_ahead_of(&three), Some(0), "a parent past the reserved slot was not queued");
        let waiting = registry.get(&three).expect("the queued session is in the table");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(waiting.state(), crate::session::state::State::Queued, "a queued session ran while the daemon was full");
        let told = crate::session::reading::of_session(&crate::storage::Layout::at(rig.dir.join("home")), &three)
            .map(|read| read.events)
            .unwrap_or_default();
        let hit = told.iter().find(|e| e.event_type == "resource_limit_hit").expect("a session queued at the limit has no resource_limit_hit in its log");
        assert_eq!(hit.payload["limit_type"], "max_sessions");
        assert_eq!(hit.payload["action_taken"], "session_paused");

        registry.end(&one).unwrap();
        wait_for(
            || waiting.state() != crate::session::state::State::Queued,
            "the queued session to take the slot a session ended",
        );
        assert_eq!(registry.sessions_ahead_of(&three), None);
        registry.end(&two).unwrap();
        let _ = registry.kill(&three, true);
    }

    #[test]
    fn an_agent_session_the_daemon_adopted_holds_one_slot_not_two() {
        let rig = rig("cap-adopted");
        let home = rig.dir.join("home");
        let registry = Registry::with_limit(&home, Broker::new(), 2);
        let project = rig.dir.join("proj").display().to_string();
        let held = Some((View::Rendered, Arc::new(Collector::default()) as Arc<dyn Sink>, 100u16, 30u16));
        let adopted = registry.start(&project, held, None).unwrap();
        registry.inner.agent_workers.lock().unwrap().insert(adopted.clone());
        let running = crate::agents::inflight::session_opened_under(&home, "cap-adopted-wren");
        assert!(
            crate::agents::inflight::no_daemon_slot(&home).is_none(),
            "one agent session under a limit of two left no slot for a platform message: it was counted twice"
        );
        let second = crate::agents::inflight::session_opened_under(&home, "cap-adopted-finch");
        assert!(
            crate::agents::inflight::no_daemon_slot(&home).is_some(),
            "the control: two agent sessions under a limit of two still left a slot"
        );
        drop((running, second));
        registry.inner.agent_workers.lock().unwrap().remove(&adopted);
        let _ = registry.kill(&adopted, true);
    }

    #[test]
    fn a_session_an_agent_runs_holds_a_daemon_slot_like_any_other() {
        let rig = rig("cap-agents");
        let home = rig.dir.join("home");
        let registry = Registry::with_limit(&home, Broker::new(), 3);
        let project = rig.dir.join("proj").display().to_string();
        let agents: Vec<_> = (0..3)
            .map(|_| crate::agents::inflight::session_opened_under(&home, "cap-agents-heron"))
            .collect();
        assert!(
            crate::agents::inflight::no_daemon_slot(&home).is_some_and(|why| why.contains("max_concurrent_sessions")),
            "three agent sessions under a limit of three left a slot for a platform message"
        );
        let held = Some((View::Rendered, Arc::new(Collector::default()) as Arc<dyn Sink>, 100u16, 30u16));
        let queued = registry.start(&project, held, None).unwrap();
        assert_eq!(
            registry.sessions_ahead_of(&queued),
            Some(0),
            "a session started while agents held every slot was not queued"
        );
        drop(agents);
        wait_for(|| registry.sessions_ahead_of(&queued).is_none(), "the queued session to take a slot the agents freed");
        let _ = registry.kill(&queued, true);
    }

    #[test]
    fn an_idle_session_whose_client_left_keeps_its_thread_and_its_slot() {
        let rig = rig("idle-live");
        let registry = Registry::with_limit(rig.dir.join("home"), Broker::new(), 1);
        let project = rig.dir.join("proj").display().to_string();
        let sink = Arc::new(Collector::default());
        let one = registry.start(&project, Some((View::Rendered, sink.clone() as Arc<dyn Sink>, 100, 30)), None).unwrap();
        let handle = registry.get(&one).unwrap();
        wait_for(|| handle.state() == crate::session::state::State::WaitingUserInput, "the idle prompt");
        let queued = registry.start(&project, None, None).unwrap();
        registry.detach_client(&one, registry.first_client_id(&one).unwrap(), CLIENT_LEFT);
        std::thread::sleep(Duration::from_millis(150));
        assert!(!handle.finished.load(Ordering::SeqCst));
        assert_eq!(handle.state(), crate::session::state::State::WaitingUserInput);
        assert_eq!(registry.sessions_ahead_of(&queued), Some(0));
        registry.attach(&one, View::Rendered, Arc::new(Collector::default()) as Arc<dyn Sink>, 100, 30).unwrap();
        registry.end(&one).unwrap();
        wait_for(|| registry.sessions_ahead_of(&queued).is_none(), "the deliberate end to free its slot");
        registry.end(&queued).unwrap();
    }

    #[test]
    fn the_latest_session_for_a_project_is_findable_without_its_id() {
        let rig = rig("latest");
        let project = rig.dir.join("proj").display().to_string();
        assert_eq!(rig.registry.latest_for_project(&project), None);

        let id = rig.registry.start(&project, None, None).unwrap();
        assert_eq!(rig.registry.latest_for_project(&project), Some(id.clone()));

        let other = rig.dir.join("home").display().to_string();
        assert_eq!(rig.registry.latest_for_project(&other), None);

        rig.registry.end(&id).unwrap();
        wait_for(
            || rig.registry.latest_for_project(&project).is_none(),
            "the ended session to stop being offered",
        );
    }

    #[test]
    fn a_session_log_that_cannot_be_read_is_not_reported_as_one_with_no_gates() {
        let dir = crate::storage::scratch::root().join(format!("registry-gates-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = crate::storage::Layout::at(&dir);
        std::fs::create_dir_all(layout.session_events("s_unread")).unwrap();
        let gates = gates_from_the_log(&layout, "s_unread");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            gates["unreadable"].as_str().is_some_and(|why| why.contains("could not be read")),
            "a log that could not be read answered as a session with no gates: {gates}"
        );
    }

    #[test]
    fn the_latest_session_for_a_project_is_the_one_started_last() {
        let rig = rig("latest-two");
        let project = rig.dir.join("proj").display().to_string();
        let first = rig.registry.start(&project, None, None).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let second = rig.registry.start(&project, None, None).unwrap();
        assert_eq!(
            rig.registry.latest_for_project(&project),
            Some(second.clone()),
            "`resolute attach` with no id rejoined {first}, the older of two sessions, rather than the one started last"
        );
        rig.registry.end(&first).unwrap();
        rig.registry.end(&second).unwrap();
    }

    #[test]
    fn a_project_path_that_is_not_a_directory_is_refused_before_a_thread_starts() {
        let rig = rig("badpath");
        let err = rig
            .registry
            .start("/nowhere/at/all", None, None)
            .unwrap_err();
        assert!(err.contains("not a directory"), "{err}");
        assert_eq!(rig.registry.active_count(), 0);
    }

    #[test]
    fn the_gates_a_status_reports_are_the_ones_the_log_holds() {
        let root = crate::storage::scratch::root().join(format!("registry-gates-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let layout = crate::storage::Layout::at(root.join("home"));
        let mut session = crate::session::live::LiveSession::start(
            &layout,
            crate::storage::perms::Policy::default(),
            4096,
            root.to_str().unwrap(),
            "m",
            serde_json::Map::new(),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let record = |session: &mut crate::session::live::LiveSession, kind: &str, fields: Value| {
            session
                .record(kind, fields.as_object().unwrap().clone())
                .unwrap();
        };
        record(&mut session, "gate_change", json!({"from_gate": "SCOPE", "to_gate": "PLAN", "mode": "yankee", "trigger": "declared"}));
        record(&mut session, "lock_engaged", json!({"gate": "ATTACK", "reason": "plan not approved", "held_by": "sentinel"}));
        record(&mut session, "lock_engaged", json!({"gate": "VERIFY", "reason": "no evidence", "held_by": "sentinel"}));
        record(&mut session, "lock_released", json!({"gate": "VERIFY", "reason": "evidence"}));
        let id = session.id().to_string();
        drop(session);
        let gates = gates_from_the_log(&layout, &id);
        assert_eq!(gates["current"]["gate"], json!("PLAN"), "{gates}");
        assert_eq!(gates["current"]["mode"], json!("yankee"), "{gates}");
        assert_eq!(gates["locked"], json!(["ATTACK"]), "{gates}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_oversized_relay_result_is_stubbed_before_the_caller_sees_it() {
        let big = "x".repeat(crate::mcp::broker::RELAY_RESULT_LIMIT_BYTES + 100);
        let payload = json!({
            "call_id": "c1",
            "tool": "mcp__slack__send_message",
            "success": true,
            "seq": 41,
            "result": big,
        });
        let out = relay_size_limited(&payload, crate::mcp::broker::RELAY_RESULT_LIMIT_BYTES);
        let result = out.get("result").and_then(Value::as_str).unwrap();
        assert!(result.len() < big.len(), "the caller got the whole thing");
        assert_eq!(
            out.get("result_stubbed").and_then(Value::as_bool),
            Some(true)
        );
        assert!(out.get("result_size").and_then(Value::as_u64).unwrap() > big.len() as u64 - 10);
        assert_eq!(
            payload.get("result").and_then(Value::as_str).unwrap().len(),
            big.len()
        );
    }

    #[test]
    fn a_small_result_and_a_native_tool_pass_through_unchanged() {
        let small = json!({"call_id": "c1", "tool": "mcp__slack__ping", "result": "pong"});
        assert_eq!(relay_size_limited(&small, crate::mcp::broker::RELAY_RESULT_LIMIT_BYTES), small);

        let native = json!({
            "call_id": "c2",
            "tool": "Read",
            "result": "y".repeat(crate::mcp::broker::RELAY_RESULT_LIMIT_BYTES + 100),
        });
        assert_eq!(relay_size_limited(&native, crate::mcp::broker::RELAY_RESULT_LIMIT_BYTES), native);
    }

    #[test]
    fn a_log_state_keeps_a_session_live_without_clients() {
        let rig = rig("undetach");
        let sink = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, sink.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| sink.rendered().contains("RESOLUTE"), "the header");
        let session = rig.registry.get(&id).expect("the session");

        wait_for(|| session.state() == crate::session::state::State::WaitingUserInput, "the idle prompt");
        rig.registry.detach_client(&id, rig.registry.first_client_id(&id).unwrap(), CLIENT_LEFT);
        assert_eq!(session.state(), crate::session::state::State::WaitingUserInput);

        session.mirror_state(crate::session::state::State::WaitingUserInput);
        assert_eq!(
            session.state(),
            crate::session::state::State::WaitingUserInput,
            "a session without clients lost its live state"
        );

        let watcher = Arc::new(Collector::default());
        rig.registry
            .attach(&id, View::Rendered, watcher as Arc<dyn Sink>, 100, 30)
            .unwrap();
        session.mirror_state(crate::session::state::State::WaitingUserInput);
        assert_eq!(
            session.state(),
            crate::session::state::State::WaitingUserInput,
            "an attached session stopped following its own log"
        );
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn a_daemon_session_draws_for_a_terminal_and_not_for_a_pipe() {
        let rig = rig("tty");
        let sink = Arc::new(Collector::default());
        let id = rig
            .registry
            .start(
                &rig.dir.join("proj").display().to_string(),
                Some((View::Rendered, sink.clone() as Arc<dyn Sink>, 100, 30)),
                None,
            )
            .unwrap();
        wait_for(|| sink.rendered().contains("RESOLUTE"), "the header");
        wait_for(
            || {
                sink.rendered()
                    .contains(crate::cli::ui::term::ansi::CLEAR_SCREEN)
            },
            "the clear-screen the header draws only for a terminal",
        );

        let drawn = sink.rendered();
        let bare = drawn
            .as_bytes()
            .windows(2)
            .filter(|w| w[1] == b'\n' && w[0] != b'\r')
            .count()
            + usize::from(drawn.starts_with('\n'));
        assert_eq!(
            bare, 0,
            "a bare newline reached a client in raw mode; it stair-steps"
        );
        assert!(
            drawn.contains(crate::cli::ui::term::ansi::BRACKETED_PASTE_ON),
            "bracketed paste was never enabled for the client"
        );
        rig.registry.end(&id).unwrap();
    }

    const ADMISSION_WINDOW: Duration = Duration::from_secs(2);

    struct Interposer {
        release: Mutex<Option<std::sync::mpsc::Sender<()>>>,
        written: Arc<AtomicBool>,
        entered: AtomicBool,
        written_before_admission: AtomicBool,
    }

    impl Interposer {
        fn new(release: std::sync::mpsc::Sender<()>, written: Arc<AtomicBool>) -> Interposer {
            Interposer {
                release: Mutex::new(Some(release)),
                written,
                entered: AtomicBool::new(false),
                written_before_admission: AtomicBool::new(false),
            }
        }
    }

    impl Sink for Interposer {
        fn device(&self) -> Option<String> {
            None
        }

        fn asks_a_person(&self) -> bool {
            true
        }

        fn send(&self, message: &ServerMessage) {
            if !matches!(message, ServerMessage::Attached { .. })
                || self.entered.swap(true, Ordering::SeqCst)
            {
                return;
            }
            if let Some(release) = self
                .release
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                let _ = release.send(());
            }
            let deadline = Instant::now() + ADMISSION_WINDOW;
            while Instant::now() < deadline {
                if self.written.load(Ordering::SeqCst) {
                    self.written_before_admission.store(true, Ordering::SeqCst);
                    return;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    #[test]
    fn a_client_is_never_admitted_on_a_state_another_writer_has_replaced() {
        let rig = rig("admission");
        let project = rig.dir.join("proj").display().to_string();
        let id = rig.registry.start(&project, None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();

        let (release, released) = std::sync::mpsc::channel();
        let settled = Arc::new(AtomicBool::new(false));
        let interposer = Arc::new(Interposer::new(release, Arc::clone(&settled)));
        let registry = &rig.registry;
        let terminal = crate::session::state::State::Killed;

        let admitted = std::thread::scope(|scope| {
            let admitting = scope.spawn(|| {
                registry.attach_as(
                    &id,
                    1,
                    View::Rendered,
                    Arc::clone(&interposer) as Arc<dyn Sink>,
                    80,
                    24,
                    Remedy::Command,
                )
            });
            let writing = Arc::clone(&session);
            let taken = Arc::clone(&settled);
            let replacing = scope.spawn(move || {
                if released.recv_timeout(ADMISSION_WINDOW * 5).is_err() {
                    return;
                }
                let mut held = writing.state.lock().unwrap_or_else(|e| e.into_inner());
                *held = terminal;
                taken.store(true, Ordering::SeqCst);
            });
            let admitted = admitting.join().unwrap();
            replacing.join().unwrap();
            admitted
        });

        assert!(
            interposer.entered.load(Ordering::SeqCst),
            "the attach never reached the point a client is admitted, so nothing was measured"
        );
        assert!(
            settled.load(Ordering::SeqCst),
            "the admission was never opened or the concurrent writer never took the state, \
             so the two were never in contention"
        );
        assert!(
            session.state().is_terminal(),
            "the session is not terminal after the writer set it, so the writer wrote nowhere"
        );
        assert!(
            !(interposer.written_before_admission.load(Ordering::SeqCst) && admitted.is_ok()),
            "a client was admitted on a state a concurrent writer had already replaced with \
             {}: the check and the admission are not one decision, so an attach can be \
             accepted against a session that is already terminal",
            terminal.as_str()
        );

        rig.registry.kill(&id, true).unwrap();
        wait_for(
            || session.finished.load(Ordering::SeqCst),
            "the session to stop",
        );
    }

    #[test]
    fn a_client_is_never_admitted_to_a_session_that_has_released_its_thread() {
        let rig = rig("settled");
        let project = rig.dir.join("proj").display().to_string();
        let id = rig.registry.start(&project, None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();

        let (release, released) = std::sync::mpsc::channel();
        let settled = Arc::new(AtomicBool::new(false));
        let interposer = Arc::new(Interposer::new(release, Arc::clone(&settled)));
        let registry = &rig.registry;

        let admitted = std::thread::scope(|scope| {
            let admitting = scope.spawn(|| {
                registry.attach_as(
                    &id,
                    1,
                    View::Rendered,
                    Arc::clone(&interposer) as Arc<dyn Sink>,
                    80,
                    24,
                    Remedy::Command,
                )
            });
            let settling = Arc::clone(&session);
            let taken = Arc::clone(&settled);
            let releasing = scope.spawn(move || {
                if released.recv_timeout(ADMISSION_WINDOW * 5).is_err() {
                    return;
                }
                settling.settle();
                taken.store(true, Ordering::SeqCst);
            });
            let admitted = admitting.join().unwrap();
            releasing.join().unwrap();
            admitted
        });

        assert!(
            interposer.entered.load(Ordering::SeqCst),
            "the attach never reached the point a client is admitted, so nothing was measured"
        );
        assert!(
            settled.load(Ordering::SeqCst),
            "the admission was never opened or the session never released its thread, \
             so the two were never in contention"
        );
        assert!(
            session.finished.load(Ordering::SeqCst),
            "the session does not report a released thread, so nothing was settled"
        );
        assert!(
            !(interposer.written_before_admission.load(Ordering::SeqCst) && admitted.is_ok()),
            "a client was admitted to a session that had already released the thread it \
             would be talking to, so the check and the admission are not one decision"
        );

        rig.registry.kill(&id, true).unwrap();
        wait_for(
            || rig.registry.get(&id).is_none(),
            "the session to leave the table",
        );
    }

    #[test]
    fn resuming_a_session_cannot_outlive_the_landing_that_ended_it() {
        let rig = rig("resumerace");
        let project = rig.dir.join("proj").display().to_string();
        let id = rig.registry.start(&project, None, None).unwrap();
        let session = rig.registry.get(&id).unwrap();
        session.set_state(crate::session::state::State::Detached);

        let (release, released) = std::sync::mpsc::channel();
        let settled = Arc::new(AtomicBool::new(false));
        let interposer = Arc::new(Interposer::new(release, Arc::clone(&settled)));
        let registry = &rig.registry;
        let landing = crate::session::state::State::Detached;
        let sized = session.size.lock().unwrap_or_else(|e| e.into_inner());

        let admitted = std::thread::scope(|scope| {
            let admitting = scope.spawn(|| {
                registry.attach_as(
                    &id,
                    1,
                    View::Rendered,
                    Arc::clone(&interposer) as Arc<dyn Sink>,
                    80,
                    24,
                    Remedy::Command,
                )
            });
            let landed = Arc::clone(&session);
            let taken = Arc::clone(&settled);
            let ending = scope.spawn(move || {
                if released.recv_timeout(ADMISSION_WINDOW * 5).is_err() {
                    return;
                }
                landed.settle();
                landed.set_state(landing);
                taken.store(true, Ordering::SeqCst);
            });
            let deadline = Instant::now() + ADMISSION_WINDOW * 6;
            while Instant::now() < deadline && !settled.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
            drop(sized);
            ending.join().unwrap();
            admitting.join().unwrap()
        });

        assert!(
            interposer.entered.load(Ordering::SeqCst),
            "the attach never reached the point a client is admitted, so nothing was measured"
        );
        assert!(
            settled.load(Ordering::SeqCst),
            "the session never landed, so the resume and the landing were never in contention"
        );
        assert_eq!(
            admitted.as_ref().ok(),
            Some(&Role::Interactive),
            "the resume was not the interactive client, so the size write this test \
             sequences on never runs and nothing is measured: {admitted:?}"
        );
        assert_ne!(
            session.state(),
            crate::session::state::State::Running,
            "a session that has landed and released its thread is running in the live \
             table, because the resume was applied to a state read before the landing \
             replaced it"
        );

        rig.registry.kill(&id, true).unwrap();
        wait_for(
            || rig.registry.get(&id).is_none(),
            "the session to leave the table",
        );
    }

    #[test]
    fn an_attach_to_a_detached_session_restores_the_state_its_worker_last_logged_and_invents_none() {
        let rig = rig("attachrestores");
        let project = rig.dir.join("proj").display().to_string();
        let id = rig.registry.start(&project, None, None).unwrap();
        let handle = rig.registry.get(&id).unwrap();
        handle.set_state(crate::session::state::State::Detached);
        handle.mirror_state(crate::session::state::State::Running);
        handle.mirror_state(crate::session::state::State::WaitingUserInput);
        assert_eq!(handle.state(), crate::session::state::State::Detached, "the fixture did not hold the session detached with no client");
        let sink = Arc::new(Collector::default());
        rig.registry
            .attach_as(&id, 7, View::Rendered, sink.clone() as Arc<dyn Sink>, 80, 24, Remedy::Command)
            .unwrap();
        let states: Vec<String> = sink
            .frames
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter_map(|frame| match frame {
                ServerMessage::State { state, .. } => Some(state.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            states.last().map(String::as_str),
            Some("waiting_user_input"),
            "an attach told the client a state the worker never moved to after it last logged waiting, so a client whose input has ended waits for an idle that already came: {states:?}"
        );
        assert!(!states.iter().any(|state| state == "running"), "an attach broadcast `running` with no transition behind it: {states:?}");
        assert_eq!(handle.state(), crate::session::state::State::WaitingUserInput, "the live table did not take the state the worker last logged");
        rig.registry.kill(&id, true).unwrap();
        wait_for(|| handle.finished.load(Ordering::SeqCst), "the session to stop");
    }

    #[test]
    fn a_terminal_state_in_the_live_table_has_no_outbound_transitions() {
        let rig = rig("terminalmirror");
        let project = rig.dir.join("proj").display().to_string();
        let id = rig.registry.start(&project, None, None).unwrap();
        let handle = rig.registry.get(&id).unwrap();

        wait_for(|| handle.state() == crate::session::state::State::WaitingUserInput, "the live control before the operator kill");
        rig.registry.kill(&id, true).unwrap();
        assert_eq!(handle.state(), crate::session::state::State::Killed, "the real operator kill did not land");
        handle.mirror_state(crate::session::state::State::WaitingUserInput);
        assert_eq!(
            handle.state(),
            crate::session::state::State::Killed,
            "a logged transition moved the live table OUT of a terminal state"
        );

        let control = rig.registry.start(&project, None, None).unwrap();
        let live = rig.registry.get(&control).unwrap();
        wait_for(|| live.state() == crate::session::state::State::WaitingUserInput, "the live attach control");
        live.set_state(crate::session::state::State::Killed);
        live.mirror_state(crate::session::state::State::WaitingUserInput);
        assert_eq!(live.state(), crate::session::state::State::Killed);
        assert!(!live.finished.load(Ordering::SeqCst), "the attach control already finished");
        let sink = Arc::new(Collector::default());
        let refused = rig.registry.attach_as(
            &control,
            1,
            View::Rendered,
            sink as Arc<dyn Sink>,
            80,
            24,
            Remedy::Command,
        );
        assert!(
            refused.as_ref().is_err_and(|text| text.contains("(stopped)")),
            "the live terminal-state guard did not refuse the attach: {refused:?}"
        );

        let _ = rig.registry.kill(&control, true);

        handle.set_state(crate::session::state::State::Detached);
        assert_eq!(
            handle.state(),
            crate::session::state::State::Killed,
            "the last client leaving un-terminaled a killed session (detach_client)"
        );
        handle.mirror_state(crate::session::state::State::Running);
        assert_eq!(
            handle.state(),
            crate::session::state::State::Killed,
            "a second logged transition moved it after the first was refused"
        );

        let second = rig.registry.start(&project, None, None).unwrap();
        let running = rig.registry.get(&second).unwrap();
        running.mirror_state(crate::session::state::State::WaitingPermission);
        assert_eq!(
            running.state(),
            crate::session::state::State::WaitingPermission,
            "a live session stopped mirroring its own logged transitions"
        );
        running.set_state(crate::session::state::State::Detached);
        assert_eq!(
            running.state(),
            crate::session::state::State::Detached,
            "a live session could no longer be detached, so the guard is too wide"
        );

        rig.registry.kill(&id, true).unwrap();
        rig.registry.kill(&second, true).unwrap();
        wait_for(
            || handle.finished.load(Ordering::SeqCst) && running.finished.load(Ordering::SeqCst),
            "both sessions to stop",
        );
    }
    #[test]
    fn mcp_tools_reads_null_until_the_session_publishes_and_empty_only_when_no_server_is_connected() {
        let counted = crate::session::turn::McpToolCount { server: "shelf".into(), offered: 41, loaded: 3 };
        assert_eq!(super::mcp_tools_said(None), Value::Null, "a session that has not published its menu reads as if it had no MCP servers");
        assert_eq!(super::mcp_tools_said(Some(&[])), json!([]), "a session with no MCP server does not read as an empty list");
        assert_eq!(super::mcp_tools_said(Some(&[counted])), json!([{"server": "shelf", "offered": 41, "loaded": 3}]));
    }

    #[test]
    fn a_tool_report_uses_one_published_snapshot() {
        use crate::session::turn::ToolSurfaceSink;
        let rig = rig("tool-snapshot");
        let parent = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let session = rig.registry.get(&parent).unwrap();
        struct Cleanup(Registry, String);
        impl Drop for Cleanup { fn drop(&mut self) { let _ = self.0.kill(&self.1, true); } }
        let _cleanup = Cleanup(rig.registry.clone(), parent);
        let publisher = OfferedTools(Arc::clone(&session));
        publisher.publish(&["Read".into()]);
        let worker = std::thread::spawn(move || {
            for n in 0..100_000 {
                publisher.publish(&vec!["Read".to_string(); 1 + n % 17]);
                std::thread::yield_now();
            }
        });
        for _ in 0..20_000 {
            let row = session.row();
            assert_eq!(row["tool_count"].as_u64().unwrap() as usize, row["tool_list"].as_array().unwrap().len(), "one row mixed two offered snapshots");
        }
        worker.join().unwrap();
    }

    #[test]
    fn canary_dispatch_dedupes_waiting_and_recorded_identities() {
        let rig = rig("canary-queue-identity");
        let parent = rig.registry.start(rig.dir.join("proj").to_str().unwrap(), None, None).unwrap();
        let owner = rig.registry.get(&parent).unwrap();
        struct Cleanup(Registry, String);
        impl Drop for Cleanup { fn drop(&mut self) { let _ = self.0.kill(&self.1, true); } }
        let _cleanup = Cleanup(rig.registry.clone(), parent.clone());
        wait_for(|| owner.state() == crate::session::state::State::WaitingUserInput, "the parent prompt");
        let _scope = WorkerRegistry::enter(rig.registry.clone());
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let mut child = crate::session::live::LiveSession::start_child(&layout, Default::default(), 4096, rig.dir.join("proj").to_str().unwrap(), "test/model", &parent, &crate::session::subagent::SpawnParams::new("bounded"), serde_json::Map::new(), None).unwrap();
        let registration = ChildRegistration::current(&parent, &child).unwrap().unwrap();
        registration.observe(&mut child);
        child.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        let args = serde_json::json!({"action":"poll","session_id":"bg_missing"}).as_object().unwrap().clone();
        for _ in 0..5 { rig.registry.request_canary_control_identified(child.id(), "c_queue", "runtime_over", "Process", args.clone(), "canary_same").unwrap(); }
        assert_eq!(registration.session.external.lock().unwrap().len(), 1, "retries filled the queue with one identity");
        rig.registry.take_canary_control(child.id()).unwrap();
        child.record("tool_call", serde_json::json!({"tool":"Process","call_id":"canary_same","args":args,"budget_remaining":{}}).as_object().unwrap().clone()).unwrap();
        rig.registry.request_canary_control_identified(child.id(), "c_queue", "runtime_over", "Process", args.clone(), "canary_same").unwrap();
        assert!(rig.registry.take_canary_control(child.id()).is_none(), "a recorded identity was pushed again");
        rig.registry.request_canary_control_identified(child.id(), "c_queue", "runtime_over", "Process", args, "canary_other").unwrap();
        assert_eq!(rig.registry.take_canary_control(child.id()).unwrap().call_id, "canary_other");
        child.end(crate::session::state::State::Completed, crate::session::state::Reason::TaskComplete).unwrap();
    }

    #[test]
    fn a_retried_canary_at_the_prompt_runs_once_even_with_a_stale_copy() {
        let rig = rig("canary-prompt-once");
        let terminal = Arc::new(Collector::default());
        let id = rig.registry.start(rig.dir.join("proj").to_str().unwrap(), Some((View::Rendered, terminal.clone(), 80, 24)), None).unwrap();
        let owner = rig.registry.get(&id).unwrap();
        struct Cleanup(Registry, String);
        impl Drop for Cleanup { fn drop(&mut self) { let _ = self.0.kill(&self.1, true); } }
        let _cleanup = Cleanup(rig.registry.clone(), id.clone());
        wait_for(|| owner.state() == crate::session::state::State::WaitingUserInput, "the prompt");
        let _scope = crate::sandbox::kill::own_processes_scoped(&id);
        let _jobs = crate::sandbox::kill::session_processes_scoped(&id);
        let job = crate::tools::process::spawn("exec sleep 30", &rig.dir.join("proj"), crate::sandbox::run::Posture { waiver: Default::default(), sandboxed: false }, &Default::default()).unwrap();
        let args = serde_json::json!({"action":"kill","session_id":job}).as_object().unwrap().clone();
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let _registry = WorkerRegistry::enter(rig.registry.clone());
        let mut canary = crate::tools::canary::state::Canary::from_value(&serde_json::json!({"canary_id":"c_once","name":"watch","session":id,"target_type":"job","target":job,"interval_sec":5,"alert_conditions":["runtime_over=0 => stop"],"status":"killed","created_at":"","created_unix":1})).unwrap();
        let queued = crate::tools::canary::sample::queued("canary_alert", serde_json::json!({"canary_id":canary.id,"canary_name":canary.name,"alert":"runtime_over","alert_value":"runtime_sec=1","control_action":"stop"}).as_object().unwrap().clone());
        let identity = queued["payload"]["canary_event_id"].as_str().unwrap().to_string();
        canary.pending.push(queued.clone());
        crate::tools::canary::state::save(&layout, Default::default(), &canary).unwrap();
        crate::events::log::EventLog::open(&layout, &id, Default::default(), 4096).unwrap().append(crate::events::Event::new(0, crate::events::clock::now_iso8601(), id.clone(), "canary_alert", queued["payload"].as_object().unwrap().clone())).unwrap();
        for _ in 0..5 { crate::tools::canary::effects::retry_pending(&layout, Default::default()); }
        let calls = |named: &str| crate::session::reading::of_session(&layout, &id).unwrap().events.iter().filter(|event| event.event_type == "tool_call" && event.payload.get("call_id").and_then(Value::as_str) == Some(named)).count();
        let answer_permission = || {
            for pending in rig.registry.broker().outstanding(&id) {
                rig.registry.broker().decide(&id, &pending.call_id, Answer::Once, "operator").unwrap();
            }
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            answer_permission();
            if calls(&identity) >= 1 && crate::tools::jobs::running_now(&job).is_some_and(|job| !job.alive) { break; }
            assert!(Instant::now() < deadline, "the first control did not stop: state={:?}, asking={}, queued={}, owned={}, rendered={}, events={:?}", owner.state(), owner.asking.load(Ordering::SeqCst), owner.external.lock().unwrap().len(), crate::tools::jobs::job_owned_by(&job, &id), terminal.rendered(), crate::session::reading::of_session(&layout, &id).unwrap().events);
            std::thread::sleep(Duration::from_millis(20));
        }
        let duplicate = crate::mcp::ExternalCall { call_id:identity.clone(), client:"canary rule".into(), client_name:serde_json::json!({"canary_id":"c_once","rule":"runtime_over"}).to_string(), tool:"Process".into(), args };
        let (reply, _) = std::sync::mpsc::channel();
        owner.push_external(duplicate, reply);
        rig.registry.request_canary_control_identified(&id, "c_barrier", "runtime_over", "Process", serde_json::json!({"action":"poll","session_id":job}).as_object().unwrap().clone(), "canary_barrier").unwrap();
        wait_for(|| { answer_permission(); calls("canary_barrier") == 1 }, "the prompt to pass the stale copy");
        assert_eq!(calls(&identity), 1, "the prompt ran a repeated canary control");
    }

    #[test]
    fn a_child_takes_its_canary_control_without_opening_external_calls() {
        let rig = rig("child-canary-control");
        let parent = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let owner = rig.registry.get(&parent).unwrap();
        struct ParentCleanup(Registry, String);
        impl Drop for ParentCleanup { fn drop(&mut self) { let _ = self.0.kill(&self.1, true); } }
        let _cleanup = ParentCleanup(rig.registry.clone(), parent.clone());
        wait_for(|| owner.state() == crate::session::state::State::WaitingUserInput, "the parent to await input");
        let _scope = WorkerRegistry::enter(rig.registry.clone());
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let mut child = crate::session::live::LiveSession::start_child(&layout, Default::default(), 4096, &rig.dir.join("proj").display().to_string(), "test/model", &parent, &crate::session::subagent::SpawnParams::new("inspect"), serde_json::Map::new(), None).unwrap();
        let registration = ChildRegistration::current(&parent, &child).unwrap().unwrap();
        registration.observe(&mut child);
        child.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        let external_refused = rig.registry.takes_external_calls(child.id()).is_err();
        let queued = rig.registry.request_canary_control(child.id(), "c_controls", "runtime_over", "Process", serde_json::json!({"action":"kill", "session_id":"bg_unstarted", "reason":"stopped by canary rule runtime_over"}).as_object().unwrap().clone());
        let elsewhere = rig.registry.take_canary_control(&parent);
        let taken = rig.registry.take_canary_control(child.id());
        let left = registration.session.external_waiting.lock().unwrap().len();
        child.end(crate::session::state::State::Completed, crate::session::state::Reason::TaskComplete).unwrap();
        assert!(queued.is_ok(), "the creating child's own canary control could not be queued: {queued:?}");
        assert!(external_refused, "a canary control opened external calls to a child");
        assert!(elsewhere.is_none(), "the parent's queue took its child's control");
        let taken = taken.expect("the child did not take its canary control");
        assert_eq!(taken.tool, "Process");
        assert_eq!(taken.args["action"], serde_json::json!("kill"));
        assert_eq!(left, 0, "the completed internal request kept a reply waiting");
    }

    #[test]
    fn a_child_registered_while_its_parents_rebel_off_is_queued_is_told_rebel_is_off() {
        let rig = rig("child-after-rebel-off");
        let parent = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let owner = rig.registry.get(&parent).unwrap();
        struct ParentCleanup(Registry, String);
        impl Drop for ParentCleanup {
            fn drop(&mut self) { let _ = self.0.kill(&self.1, true); }
        }
        let _cleanup = ParentCleanup(rig.registry.clone(), parent.clone());
        wait_for(|| owner.state() == crate::session::state::State::WaitingUserInput, "the parent to await input");
        let _scope = WorkerRegistry::enter(rig.registry.clone());
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let a_child = || crate::session::live::LiveSession::start_child(
            &layout, crate::storage::perms::Policy::default(), 4096,
            &rig.dir.join("proj").display().to_string(), "test/model", &parent,
            &crate::session::subagent::SpawnParams::new("inspect the fixture"), serde_json::Map::new(),
            None,
        ).unwrap();
        let told_off = |queued: &[crate::cli::ui::screen::Revocation]| queued.iter().any(|held| matches!(held.what, crate::cli::ui::screen::Revoked::RebelOfTheParent));
        let before = a_child();
        let control = ChildRegistration::current(&parent, &before).unwrap().unwrap();
        assert!(!told_off(&control.session().child_revocations()), "the control failed: a child registered with no Rebel withdrawal queued was told Rebel is off");
        let mut parent_queue = owner.revocations.lock().unwrap_or_else(|error| error.into_inner());
        parent_queue.push_back(crate::cli::ui::screen::Revocation { what: crate::cli::ui::screen::Revoked::Rebel, operator: "operator".into(), completed: None });
        drop(parent_queue);
        let after = a_child();
        let registered = ChildRegistration::current(&parent, &after).unwrap().unwrap();
        assert!(told_off(&registered.session().child_revocations()), "a child started while its parent's Rebel withdrawal was still queued keeps the Rebel Mode it copied from the parent");
    }

    #[test]
    fn a_parent_terminal_is_given_a_command_that_answers_its_childs_question() {
        let rig = rig("child-question-remedy");
        let parent = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let owner = rig.registry.get(&parent).unwrap();
        struct ParentCleanup(Registry, String);
        impl Drop for ParentCleanup {
            fn drop(&mut self) { let _ = self.0.kill(&self.1, true); }
        }
        let _cleanup = ParentCleanup(rig.registry.clone(), parent.clone());
        wait_for(|| owner.state() == crate::session::state::State::WaitingUserInput, "the parent to await input");
        let terminal = Arc::new(Collector::default());
        rig.registry.attach(&parent, View::Rendered, terminal.clone() as Arc<dyn Sink>, 100, 30).unwrap();
        let _scope = WorkerRegistry::enter(rig.registry.clone());
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let mut child = crate::session::live::LiveSession::start_child(
            &layout, crate::storage::perms::Policy::default(), 4096,
            &rig.dir.join("proj").display().to_string(), "test/model", &parent,
            &crate::session::subagent::SpawnParams::new("inspect the fixture"), serde_json::Map::new(),
            None,
        ).unwrap();
        let registered = ChildRegistration::current(&parent, &child).unwrap().unwrap();
        registered.observe(&mut child);
        child.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        let child_id = child.id().to_string();
        let broker = rig.registry.broker().clone();
        let asking = child_id.clone();
        let _asked = std::thread::spawn(move || {
            broker.request(super::super::perm::Pending { needs_user_password: false,
                session_id: asking,
                call_id: "call_7".into(),
                tool: "Bash".into(),
                summary: "rm -rf build/".into(),
                whole: "rm -rf build/".into(),
                classification: "write".into(),
                sandbox: "./build/**".into(),
                grant_scope: "Bash for this session".into(),
                folder_scope: String::new(),
                facts: vec!["Bash  rm -rf ./build".into()],
                details: Vec::new(),
                kind: "single".into(),
                heading: String::new(),
                confirm: false,
                answer: None,
                operator: None,
                reach: None,
            })
        });
        let shown = || terminal.rendered();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !shown().contains("Answer with `") && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let rendered = shown();
        rig.registry.broker().cancel(&child_id, "the row has read the parent's terminal");
        child.end(crate::session::state::State::Completed, crate::session::state::Reason::TaskComplete).unwrap();
        let said = rendered
            .split("Answer with `")
            .nth(1)
            .and_then(|rest| rest.split('`').next())
            .unwrap_or_else(|| panic!("the parent's terminal was not told how to answer its child's question: {rendered:?}"));
        let typed = said.replace("<yes|no|session|always|folder>", "yes");
        let words: Vec<&str> = typed.split_whitespace().collect();
        assert_eq!(&words[..5], ["resolute", "session", "approve", child_id.as_str(), "yes"], "the command is not `resolute session approve <child> <decision>`: {said}");
        let (call_id, reason) = crate::cli::session::approval_words(&words[5..]).unwrap_or_else(|refused| panic!("`{said}` is refused by the command it names: {refused}"));
        assert!(call_id.as_deref().is_some_and(|id| super::super::perm::asked_again_about(id, "call_7")), "`{said}` does not answer the call it was printed for");
        assert_eq!(reason, None, "`{said}` records a reason nobody gave: {reason:?}");
    }

    #[test]
    fn a_childs_listed_row_names_its_parent_and_a_parents_names_none() {
        let rig = rig("child-row-parent");
        let parent = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let owner = rig.registry.get(&parent).unwrap();
        struct ParentCleanup(Registry, String);
        impl Drop for ParentCleanup {
            fn drop(&mut self) { let _ = self.0.kill(&self.1, true); }
        }
        let _cleanup = ParentCleanup(rig.registry.clone(), parent.clone());
        wait_for(|| owner.state() == crate::session::state::State::WaitingUserInput, "parent fixture to await input");
        let scope = WorkerRegistry::enter(rig.registry.clone());
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let mut child = crate::session::live::LiveSession::start_child(
            &layout, crate::storage::perms::Policy::default(), 4096,
            &rig.dir.join("proj").display().to_string(), "test/model", &parent,
            &crate::session::subagent::SpawnParams::new("inspect the fixture"), serde_json::Map::new(),
            None,
        ).unwrap();
        let registered = ChildRegistration::current(&parent, &child).unwrap().unwrap();
        registered.observe(&mut child);
        child.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        let rows = rig.registry.list();
        let row_of = |id: &str| rows.iter().find(|row| row["session_id"] == id).cloned().unwrap_or_default();
        let (child_row, parent_row) = (row_of(child.id()), row_of(&parent));
        child.end(crate::session::state::State::Completed, crate::session::state::Reason::TaskComplete).unwrap();
        drop(child);
        drop(registered);
        drop(scope);
        assert_eq!(child_row["parent_session"], serde_json::json!(parent), "a sub-agent's row does not name the session that started it, so a page cannot tell its question from another session's: {child_row}");
        assert!(parent_row["parent_session"].is_null(), "the control failed: a top-level session's row names a parent: {parent_row}");
        assert!(child_row["mcp_tools"].is_null(), "a sub-agent that has not published its tools reads as having no MCP server connected: {child_row}");
    }

    #[test]
    fn input_set_aside_at_a_question_counts_as_read_until_it_is_put_back() {
        use crate::cli::ui::screen::Io;
        let rig = rig("set-aside-read");
        let parent = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let owner = rig.registry.get(&parent).unwrap();
        struct ParentCleanup(Registry, String);
        impl Drop for ParentCleanup {
            fn drop(&mut self) { let _ = self.0.kill(&self.1, true); }
        }
        let _cleanup = ParentCleanup(rig.registry.clone(), parent.clone());
        wait_for(|| owner.state() == crate::session::state::State::WaitingUserInput, "parent fixture to await input");
        let scope = WorkerRegistry::enter(rig.registry.clone());
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let mut child = crate::session::live::LiveSession::start_child(
            &layout, crate::storage::perms::Policy::default(), 4096,
            &rig.dir.join("proj").display().to_string(), "test/model", &parent,
            &crate::session::subagent::SpawnParams::new("inspect the fixture"), serde_json::Map::new(),
            None,
        ).unwrap();
        let registered = ChildRegistration::current(&parent, &child).unwrap().unwrap();
        registered.observe(&mut child);
        child.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        let session = registered.session();
        session.push_input(b"typed before the question\n");
        let counts = || { let input = session.input.lock().unwrap_or_else(|e| e.into_inner()); (input.received, input.consumed) };
        let mut io = SocketIo::new(Arc::clone(&session));
        let set_aside = io.typed_before_the_question();
        let while_asking = counts();
        io.put_back_early_input();
        let put_back = counts();
        child.end(crate::session::state::State::Completed, crate::session::state::Reason::TaskComplete).unwrap();
        drop(child);
        drop(registered);
        drop(scope);
        assert!(!set_aside.is_empty(), "the control failed: nothing was typed before the question");
        assert_eq!(while_asking.1, while_asking.0, "input set aside while a question is asked was not counted as read, so a piped client waits for it to be read before it answers: {while_asking:?}");
        assert_eq!(put_back.1, 0, "input put back after the question still counts as read, though the session has not read it: {put_back:?}");
    }

    #[test]
    fn registered_children_keep_no_interactive_identity_or_terminal_size() {
        let rig = rig("headless-capabilities");
        let parent = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let owner = rig.registry.get(&parent).unwrap();
        struct ParentCleanup(Registry, String);
        impl Drop for ParentCleanup {
            fn drop(&mut self) { let _ = self.0.kill(&self.1, true); }
        }
        let _cleanup = ParentCleanup(rig.registry.clone(), parent.clone());
        wait_for(|| owner.state() == crate::session::state::State::WaitingUserInput, "parent fixture to await input");
        let scope = WorkerRegistry::enter(rig.registry.clone());
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let mut child = crate::session::live::LiveSession::start_child(
            &layout, crate::storage::perms::Policy::default(), 4096,
            &rig.dir.join("proj").display().to_string(), "test/model", &parent,
            &crate::session::subagent::SpawnParams::new("inspect the fixture"), serde_json::Map::new(),
            None,
        ).unwrap();
        let registered = ChildRegistration::current(&parent, &child).unwrap().unwrap();
        registered.observe(&mut child);
        child.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        let id = child.id();
        assert_eq!(rig.registry.active_count(), 2, "both parent and child must count as active workers");
        assert!(rig.registry.first_client_id(id).is_none(), "registration invented a first client");
        assert!(rig.registry.interactive_client_id(id).is_none(), "registration invented interactive control");
        assert!(!rig.registry.detach_client(id, 999, CLIENT_LEFT), "a nonexistent client detached");
        assert_eq!(registered.session.state(), crate::session::state::State::Running, "detaching nobody changed child state");
        rig.registry.resize(id, 400, 90);
        assert_eq!(*registered.session.size.lock().unwrap(), (80, 24), "a headless child acquired terminal dimensions");
        let sink = Arc::new(Collector::default());
        assert_eq!(rig.registry.attach_as(id, 999, View::Events, sink.clone(), 400, 90, Remedy::Command).unwrap(), Role::ReadOnly);
        assert!(rig.registry.interactive_client_id(id).is_none(), "an event watcher became an interactive client");
        assert!(rig.registry.first_client_id(id).is_none(), "an event watcher became the first interactive client");
        assert!(rig.registry.attach_as(id, 1000, View::Rendered, sink, 80, 24, Remedy::Command).unwrap_err().contains("headless"));
        assert!(rig.registry.detach_client(id, 999, CLIENT_LEFT), "the real watcher was not removed");
        assert_eq!(registered.session.state(), crate::session::state::State::Running, "removing an observer detached the worker");
        child.end(crate::session::state::State::Completed, crate::session::state::Reason::TaskComplete).unwrap();
        drop(child);
        drop(registered);
        assert_eq!(rig.registry.active_count(), 1, "child registration outlived the worker");
        drop(scope);
    }

    #[test]
    fn ending_a_running_child_says_it_stops_now_because_it_is_killed_now() {
        let rig = rig("headless-end");
        let parent = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let owner = rig.registry.get(&parent).unwrap();
        wait_for(|| owner.state() == crate::session::state::State::WaitingUserInput, "parent fixture to await input");
        let scope = WorkerRegistry::enter(rig.registry.clone());
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let mut child = crate::session::live::LiveSession::start_child(
            &layout, crate::storage::perms::Policy::default(), 4096,
            &rig.dir.join("proj").display().to_string(), "test/model", &parent,
            &crate::session::subagent::SpawnParams::new("inspect the fixture"), serde_json::Map::new(),
            None,
        ).unwrap();
        let registered = ChildRegistration::current(&parent, &child).unwrap().unwrap();
        child.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        let id = child.id().to_string();
        let watched = registered.session.clone();
        let ender = std::thread::spawn(move || {
            wait_for(|| watched.state() == crate::session::state::State::Killed, "the child marked killed");
            let _ = child.end(crate::session::state::State::Killed, crate::session::state::Reason::OperatorInitiated);
            drop(child);
            drop(registered);
        });
        let timing = rig.registry.end(&id).unwrap();
        ender.join().unwrap();
        assert_eq!(
            timing.as_str(),
            "immediately",
            "a running child is killed the moment it is ended, and the answer told the page it stops when its turn finishes"
        );
        drop(scope);
    }

    #[test]
    fn a_detached_childs_reminder_falls_back_to_the_operator_and_a_live_child_is_woken() {
        let rig = rig("child-reminder-restart");
        let parent = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let owner = rig.registry.get(&parent).unwrap();
        wait_for(|| owner.state() == crate::session::state::State::WaitingUserInput, "parent waiting");
        let scope = WorkerRegistry::enter(rig.registry.clone());
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let policy = crate::storage::perms::Policy::default();
        let mut child = crate::session::live::LiveSession::start_child(
            &layout, policy, 4096, &rig.dir.join("proj").display().to_string(), "test/model", &parent,
            &crate::session::subagent::SpawnParams::new("inspect the fixture"), serde_json::Map::new(), None,
        ).unwrap();
        let registered = ChildRegistration::current(&parent, &child).unwrap().unwrap();
        child.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        let id = child.id().to_string();
        let roots = crate::storage::stores::Roots::under_home(&layout);
        roots.ensure().unwrap();
        let store = crate::storage::schedule::Schedule::at(roots.get(crate::storage::stores::Store::Schedule), policy).unwrap();
        let draft = |title: &str| crate::storage::schedule::Draft {
            title: title.to_string(), location: String::new(), notes: String::new(), color: String::new(),
            starts_at: 600, duration_secs: 1800, all_day: false, repeat: "never".into(),
            reminder_secs: Some(600), zone: String::new(),
        };
        let live = store.create(&draft("Live reminder")).unwrap();
        store.remind_the_agent(live, Some(&id)).unwrap();
        assert_eq!(super::super::reminders::wake_the_agents(&layout, &roots, policy, 0, None), 1);
        assert!(store.notice_for(live, 600).unwrap().and_then(|notice| notice.delivered_at).is_some());
        assert_eq!(super::super::reminders::drain_for_the_agent(&layout, &id, policy).len(), 1);
        child.detach(crate::session::state::Reason::GracePeriodExpired).unwrap();
        drop(child);
        drop(registered);
        assert!(rig.registry.get(&id).is_none(), "the control left a live worker registered");
        let missed = store.create(&draft("Detached reminder")).unwrap();
        store.remind_the_agent(missed, Some(&id)).unwrap();
        let heard = rig.registry.hear_a_canary(&id, "Reminder due");
        let told = super::super::reminders::wake_the_agents(&layout, &roots, policy, 0, None);
        let notice = store.notice_for(missed, 600).unwrap();
        let queued = super::super::reminders::waits_for_the_agent(&layout, &id);
        rig.registry.end(&parent).unwrap();
        drop(scope);
        assert!(matches!(heard, CanaryHeard::NotResumed(ref why) if why.contains("detached child")), "{heard:?}");
        assert_eq!(told, 0, "a detached child without a worker acknowledged a reminder");
        assert!(!queued, "a reminder remained queued for a child nothing woke");
        assert!(notice.is_none_or(|notice| notice.sent_at.is_none() && notice.delivered_at.is_none()), "operator fallback was suppressed");
    }

    #[test]
    fn a_shutdown_detaches_a_running_child_and_does_not_kill_it() {
        let rig = rig("headless-shutdown");
        let parent = rig.registry.start(&rig.dir.join("proj").display().to_string(), None, None).unwrap();
        let owner = rig.registry.get(&parent).unwrap();
        wait_for(|| owner.state() == crate::session::state::State::WaitingUserInput, "parent fixture to await input");
        let scope = WorkerRegistry::enter(rig.registry.clone());
        let layout = crate::storage::Layout::at(rig.dir.join("home"));
        let mut child = crate::session::live::LiveSession::start_child(
            &layout, crate::storage::perms::Policy::default(), 4096,
            &rig.dir.join("proj").display().to_string(), "test/model", &parent,
            &crate::session::subagent::SpawnParams::new("inspect the fixture"), serde_json::Map::new(),
            None,
        ).unwrap();
        let registered = ChildRegistration::current(&parent, &child).unwrap().unwrap();
        child.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        let id = child.id().to_string();
        rig.registry.notify_shutdown();
        let detached = rig.registry.detach_remaining();
        assert!(detached.iter().any(|d| d.id == id), "the running child was not detached at shutdown");
        assert_eq!(registered.session.state(), crate::session::state::State::Detached, "the child was killed at shutdown instead of detached");
        assert!(registered.session.detached_by_shutdown(), "the child's turn is not told it was detached for a shutdown");
        child.detach(crate::session::state::Reason::GracePeriodExpired).unwrap();
        drop(child);
        drop(registered);
        assert_eq!(crate::session::Meta::read(&layout, &id).unwrap().state, crate::session::state::State::Detached, "dropping the registration ended a detached child");
        drop(scope);
    }

}

#[cfg(test)]
mod remedy_tests {
    use super::*;

    #[test]
    fn a_caller_is_only_ever_told_to_do_something_it_can_do() {
        let cases = [
            Absent::Unknown,
            Absent::Terminal {
                state: "killed".to_string(),
            },
            Absent::Unexaminable {
                err: "permission denied".to_string(),
            },
        ];
        for absent in &cases {
            let over_a_method = absent.told_to("s_4a2b3c9d", Remedy::Method);
            assert!(
                !over_a_method.contains("resolute "),
                "a caller that speaks over the method surface was told to run a \
                 command it has no way to run: {over_a_method}"
            );
            let at_a_terminal = absent.told_to("s_4a2b3c9d", Remedy::Command);
            assert!(
                at_a_terminal.contains("s_4a2b3c9d"),
                "the answer does not name the session it is about: {at_a_terminal}"
            );
        }
    }

    #[test]
    fn each_surface_is_told_the_same_fact_and_its_own_next_step() {
        for (absent, fact) in [
            (
                Absent::Unknown,
                "Session s_4a2b3c9d is not one this daemon knows.",
            ),
            (
                Absent::Terminal {
                    state: "killed".to_string(),
                },
                "Session s_4a2b3c9d has already ended (stopped), so it cannot be attached or resumed.",
            ),
            (
                Absent::Unexaminable {
                    err: "permission denied".to_string(),
                },
                "Session s_4a2b3c9d has a record that cannot be examined: \
                 permission denied.",
            ),
        ] {
            for remedy in [Remedy::Command, Remedy::Method] {
                let said = absent.told_to("s_4a2b3c9d", remedy);
                assert!(
                    said.starts_with(fact),
                    "the fact a surface is told is not the one every surface is \
                     told: {said}"
                );
            }
        }

        let absent = Absent::Unknown;
        let at_a_terminal = absent.told_to("s_4a2b3c9d", Remedy::Command);
        let over_a_method = absent.told_to("s_4a2b3c9d", Remedy::Method);
        assert!(
            at_a_terminal.contains("resolute sessions"),
            "a terminal is not told the command that lists them: {at_a_terminal}"
        );
        assert!(
            over_a_method.contains("session.list"),
            "a method caller is not told the method that lists them: {over_a_method}"
        );
        assert_ne!(
            at_a_terminal, over_a_method,
            "both surfaces were given the same next step, so one of them cannot \
             take it"
        );
    }

}

#[cfg(test)]
mod data_file_permissions {
    #[test]
    fn detached_status_follows_the_configured_data_mode() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("detached-data-mode-{}-{:?}", std::process::id(), std::thread::current().id()));
        let layout = crate::storage::Layout::at(&root);
        let cfg = crate::config::from_str_for_test("file_permissions = \"0640\"\n");
        crate::cli::display_redaction::with_configuration(cfg, || super::keep_detached_status(&layout, "example", serde_json::json!({})).unwrap());
        let mode = std::fs::metadata(layout.session("example").join("daemon_state.json")).unwrap().permissions().mode() & 0o777;
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(mode, 0o640, "detached status ignored file_permissions");
    }
}

#[cfg(test)]
mod what_waits {
    #[test]
    fn a_terminal_is_told_a_waiting_summary_without_its_control_sequences() {
        let pending = super::super::perm::Pending { needs_user_password: false,
            session_id: "s_waits".into(),
            call_id: "call_1".into(),
            tool: "Bash".into(),
            summary: "run \u{1b}[2J\u{1b}]0;owned\u{7}hook\u{202e}txt".into(),
            whole: String::new(),
            classification: String::new(),
            sandbox: String::new(),
            grant_scope: String::new(),
            folder_scope: String::new(),
            facts: Vec::new(),
            details: Vec::new(),
            kind: String::new(),
            heading: String::new(),
            confirm: false,
            answer: None,
            operator: None,
            reach: None,
        };
        let told = super::Waiting::Permission(pending).told_in_a_terminal();
        assert!(!told.contains('\u{1b}') && !told.contains('\u{7}') && !told.contains('\u{202e}'), "a waiting question's summary reached the terminal with its control sequences: {told:?}");
        assert!(told.contains("run ") && told.contains("hook"), "the control failed: the summary itself was not told: {told:?}");
    }
}
