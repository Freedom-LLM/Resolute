use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};

use super::protocol::{ClientMessage, Reach, ServerMessage, View, encode};
use super::registry::{Registry, Sink};

struct TerminalPending {
    lines: std::collections::VecDeque<String>,
    bytes: usize,
    closed: bool,
}

struct TerminalMessages {
    pending: Mutex<TerminalPending>,
    ready: std::sync::Condvar,
    gone: std::sync::atomic::AtomicBool,
    overbound: std::sync::atomic::AtomicBool,
    holder: Mutex<Option<(String, u64, std::path::PathBuf)>>,
}

pub struct Writer {
    stream: Mutex<UnixStream>,
    messages: Arc<TerminalMessages>,
    over_ssh: bool,
    in_a_multiplexer: bool,
    terminal: std::sync::atomic::AtomicBool,
}

const A_CLIENTS_ENVIRONMENT_IS_READ_TO: u64 = 256 * 1024;

fn its_environment_says_ssh(environment: &[u8]) -> bool {
    environment.split(|byte| *byte == 0).any(|entry| ["SSH_CONNECTION=", "SSH_TTY="].iter().any(|name| entry.strip_prefix(name.as_bytes()).is_some_and(|value| !value.is_empty())))
}

fn its_environment_says_a_multiplexer(environment: &[u8]) -> bool {
    environment.split(|byte| *byte == 0).any(|entry| ["TMUX=", "STY="].iter().any(|name| entry.strip_prefix(name.as_bytes()).is_some_and(|value| !value.is_empty())))
}

fn where_the_client_runs(stream: &UnixStream) -> (bool, bool) {
    use std::io::Read;
    let Some(pid) = crate::mcp::listen::peer_pid(stream) else { return (false, false) };
    let mut environment = Vec::new();
    if std::fs::File::open(format!("/proc/{pid}/environ")).and_then(|file| file.take(A_CLIENTS_ENVIRONMENT_IS_READ_TO).read_to_end(&mut environment)).is_err() { return (false, false); }
    (its_environment_says_ssh(&environment), its_environment_says_a_multiplexer(&environment))
}

pub const WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

const TERMINAL_QUEUE_BYTES: usize = 4 * 1024 * 1024;
const TERMINAL_QUEUE_FRAMES: usize = 2048;

impl Writer {
    pub fn new(stream: UnixStream) -> Writer {
        let write_half = stream.try_clone();
        let gone = stream.set_write_timeout(Some(WRITE_TIMEOUT)).is_err() || write_half.is_err();
        let messages = Arc::new(TerminalMessages {
            pending: Mutex::new(TerminalPending { lines: Default::default(), bytes: 0, closed: gone }),
            ready: Default::default(), gone: std::sync::atomic::AtomicBool::new(gone),
            overbound: std::sync::atomic::AtomicBool::new(false),
            holder: Mutex::new(None),
        });
        if let Ok(mut write_half) = write_half && !gone {
            let queue = messages.clone();
            std::thread::spawn(move || {
                loop {
                    let line = {
                        let mut held = queue.pending.lock().unwrap_or_else(|err| err.into_inner());
                        while held.lines.is_empty() && !held.closed {
                            held = queue.ready.wait(held).unwrap_or_else(|err| err.into_inner());
                        }
                        let Some(line) = held.lines.pop_front() else { break; };
                        held.bytes -= line.len();
                        line
                    };
                    if write_half.write_all(line.as_bytes()).is_err() || write_half.flush().is_err() {
                        queue.gone.store(true, std::sync::atomic::Ordering::SeqCst);
                        let mut held = queue.pending.lock().unwrap_or_else(|err| err.into_inner());
                        held.closed = true;held.lines.clear();held.bytes = 0;
                        queue.ready.notify_all();
                        let _ = write_half.shutdown(std::net::Shutdown::Both);
                        break;
                    }
                }
                if queue.overbound.load(std::sync::atomic::Ordering::SeqCst) {
                    let _ = write_half.shutdown(std::net::Shutdown::Both);
                }
            });
        }
        let (over_ssh, in_a_multiplexer) = where_the_client_runs(&stream);
        Writer { stream: Mutex::new(stream), messages, over_ssh, in_a_multiplexer, terminal: std::sync::atomic::AtomicBool::new(false) }
    }

    pub fn holds_for(&self, session: Option<(&str, u64)>, home: &std::path::Path) {
        *self.messages.holder.lock().unwrap_or_else(|err| err.into_inner()) =
            session.map(|(session_id, client_id)| (session_id.to_string(), client_id, home.to_path_buf()));
    }

    fn fell_behind(&self, mut held: std::sync::MutexGuard<'_, TerminalPending>) {
        self.messages.overbound.store(true, std::sync::atomic::Ordering::SeqCst);
        let holder = self.messages.holder.lock().unwrap_or_else(|err| err.into_inner()).clone();
        let session_id = holder.as_ref().map(|(session_id, _, _)| session_id.clone()).unwrap_or_default();
        let again = match session_id.is_empty() {
            true => "`resolute sessions` lists it to attach again".to_string(),
            false => format!("attach again with `resolute attach {session_id}`"),
        };
        let last = encode(&ServerMessage::Closed {
            session_id: session_id.clone(),
            state: "detached".to_string(),
            reason: format!(
                "this terminal fell behind the session's output ({TERMINAL_QUEUE_FRAMES} messages or {TERMINAL_QUEUE_BYTES} bytes waiting), so the daemon disconnected it; the session goes on, and {again}"
            ),
        }.to_json());
        held.lines.clear();
        held.bytes = last.len();
        held.lines.push_back(last);
        held.closed = true;
        self.messages.ready.notify_all();
        drop(held);
        if let Some((session_id, client_id, home)) = holder {
            crate::daemon::log::note(
                &crate::storage::Layout::at(&home),
                &format!("session {session_id}: terminal client {client_id} fell behind its output ({TERMINAL_QUEUE_FRAMES} messages or {TERMINAL_QUEUE_BYTES} bytes waiting) and was disconnected"),
            );
        }
    }

    pub fn is_gone(&self) -> bool {
        if self.messages.gone.load(std::sync::atomic::Ordering::SeqCst)
            || self.messages.overbound.load(std::sync::atomic::Ordering::SeqCst)
        {
            return true;
        }
        use std::os::fd::AsRawFd;
        let stream = self.stream.lock().unwrap_or_else(|err| err.into_inner());
        let mut waiting = libc::pollfd { fd: stream.as_raw_fd(), events: 0, revents: 0 };
        // SAFETY: the poll array contains one initialized live terminal socket.
        unsafe { libc::poll(std::ptr::addr_of_mut!(waiting), 1, 0); }
        waiting.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0
    }

    fn close_terminal(&self) {
        self.messages.gone.store(true, std::sync::atomic::Ordering::SeqCst);
        let mut held = self.messages.pending.lock().unwrap_or_else(|err| err.into_inner());
        held.closed = true;held.lines.clear();held.bytes = 0;
        self.messages.ready.notify_all();
        let _ = self.stream.lock().unwrap_or_else(|err| err.into_inner()).shutdown(std::net::Shutdown::Both);
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.messages.pending.lock().unwrap_or_else(|err| err.into_inner()).closed = true;
        self.messages.ready.notify_all();
    }
}

impl Sink for Writer {
    fn tty(&self) -> crate::cli::ui::term::Tty {
        if self.terminal.load(std::sync::atomic::Ordering::SeqCst) { crate::cli::ui::term::Tty::Interactive }
        else { crate::cli::ui::term::Tty::Piped }
    }

    fn device(&self) -> Option<String> { None }

    fn reached_from(&self) -> Option<String> {
        self.over_ssh.then(|| match (self.terminal.load(std::sync::atomic::Ordering::SeqCst), self.in_a_multiplexer) {
            (true, false) => "a terminal over ssh from another machine".to_string(),
            (false, false) => "a program over ssh from another machine".to_string(),
            (true, true) => "a terminal in a tmux or screen session that was started over ssh, attached from this machine or another".to_string(),
            (false, true) => "a program in a tmux or screen session that was started over ssh, run from this machine or another".to_string(),
        })
    }

    fn asks_a_person(&self) -> bool { !self.is_gone() }

    fn send(&self, message: &ServerMessage) {
        if self.messages.overbound.load(std::sync::atomic::Ordering::SeqCst) { return; }
        if self.is_gone() { self.close_terminal();return; }
        let line = encode(&message.to_json());
        let held = self.messages.pending.lock().unwrap_or_else(|err| err.into_inner());
        if held.closed { return; }
        let an_answer_alone = held.lines.is_empty() && matches!(message, ServerMessage::Reply { .. } | ServerMessage::Error { .. });
        if held.lines.len() >= TERMINAL_QUEUE_FRAMES || (!an_answer_alone && held.bytes.saturating_add(line.len()) > TERMINAL_QUEUE_BYTES) {
            self.fell_behind(held);
            return;
        }
        let mut held = held;
        held.bytes += line.len();held.lines.push_back(line);
        self.messages.ready.notify_one();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Principal {
    ControlSocket,
    Page,
}

impl Principal {
    pub fn as_str(self) -> &'static str {
        match self {
            Principal::ControlSocket => "terminal",
            Principal::Page => "dashboard",
        }
    }
}

pub struct Attachment {
    session_id: Option<String>,
    client_id: Option<u64>,
    started_session: Option<String>,
    principal: Principal,
    peer: String,
    keys_sent: u64,
    input_through: u64,
    level: super::levels::Level,
    password_source: Option<String>,
}

impl Attachment {
    pub fn on_the_control_socket_of(peer: String) -> Attachment {
        Attachment::held_by(Principal::ControlSocket, peer)
    }

    pub fn for_a_page_at(peer: String) -> Attachment {
        Attachment::held_by(Principal::Page, peer)
    }

    fn held_by(principal: Principal, peer: String) -> Attachment {
        Attachment {
            session_id: None,
            client_id: None,
            started_session: None,
            principal,
            peer,
            keys_sent: 0,
            input_through: 0,
            password_source: None,
            level: match principal {
                Principal::ControlSocket => super::levels::Level::Admin,
                Principal::Page => super::levels::Level::Read,
            },
        }
    }

    pub fn acts_at(&mut self, level: super::levels::Level) {
        self.level = level;
    }

    pub fn types_passwords_as(&mut self, source: String) {
        self.password_source = Some(source);
    }

    fn below_admin(&self) -> bool {
        self.level < super::levels::Level::Admin
    }

    pub fn principal(&self) -> Principal {
        self.principal
    }

    pub(crate) fn where_a_password_is_typed(&self) -> String {
        match (self.principal, self.peer.trim()) {
            (Principal::ControlSocket, _) => "the control socket".to_string(),
            (Principal::Page, _) if self.password_source.is_some() => self.password_source.clone().unwrap_or_default(),
            (Principal::Page, "") => "a page".to_string(),
            (Principal::Page, peer) => peer.to_string(),
        }
    }

    pub fn moved_to(&mut self, peer: String) {
        self.peer = peer;
    }

    fn is_watching(&self, session_id: &str) -> bool {
        self.session_id.as_deref() == Some(session_id)
    }

    pub(crate) fn decided_by(&self) -> String {
        let road = match self.client_id {
            Some(client_id) => format!("{} client {client_id}", self.principal.as_str()),
            None => self.principal.as_str().to_string(),
        };
        match self.peer.trim().is_empty() {
            true => format!("{} on {road}", crate::cli::operator_name()),
            false => format!("{} on {road}, {}", crate::cli::operator_name(), self.peer.trim()),
        }
    }

    fn a_terminal_attached_to(&self, session_id: &str) -> bool {
        self.principal == Principal::ControlSocket && self.held_for(session_id).is_some()
    }

    pub(super) fn held_for(&self, session_id: &str) -> Option<u64> {
        (self.session_id.as_deref() == Some(session_id))
            .then_some(self.client_id)
            .flatten()
    }

    pub fn leave(&mut self, registry: &Registry) {
        if let Some(id) = self.session_id.take()
            && let Some(client_id) = self.client_id
        {
            registry.detach_client(&id, client_id, LEFT);
        }
    }
}

fn a_coordinator_at_work(registry: &Registry, id: &str, root: &std::path::Path) -> bool {
    registry.coordinates_at_work(id, root)
}

fn stores_now(
    registry: &Registry,
    named: crate::storage::stores::Store,
) -> Result<crate::storage::stores::Roots, String> {
    match crate::config::load_for_cwd(registry.home()) {
        Ok(config) => Ok(crate::storage::stores::Roots::resolve(
            &crate::storage::Layout::at(registry.home()),
            &config,
        )),
        Err(err) => Err(format!(
            "The configuration did not load, so where the {} store is kept \
             (`{}`) is not known, and nothing was read or written. \
             `resolute config check` names the problem: {}",
            named.key(),
            named.config_key(),
            err.to_string().trim()
        )),
    }
}

pub struct NamesIgnored {
    inner: Arc<dyn Sink>,
    ignored: Vec<String>,
}

impl Sink for NamesIgnored {
    fn tty(&self) -> crate::cli::ui::term::Tty { self.inner.tty() }
    fn remote_level(&self, home: &std::path::Path) -> Option<super::levels::Level> { self.inner.remote_level(home) }
    fn admission_refusal(&self, home: &std::path::Path) -> Option<String> { self.inner.admission_refusal(home) }
    fn is_a_page(&self) -> bool { self.inner.is_a_page() }
    fn reached_from(&self) -> Option<String> { self.inner.reached_from() }
    fn input_operator(&self) -> String { self.inner.input_operator() }
    fn device(&self) -> Option<String> {
        self.inner.device()
    }

    fn asks_a_person(&self) -> bool {
        self.inner.asks_a_person()
    }

    fn send(&self, message: &ServerMessage) {
        match message {
            ServerMessage::Reply { data } => {
                let mut data = data.clone();
                match data.as_object_mut() {
                    Some(object) => {
                        object.insert(
                            super::protocol::IGNORED_FIELDS.to_string(),
                            serde_json::json!(self.ignored),
                        );
                    }
                    None => {
                        data = serde_json::json!({
                            "value": data,
                            super::protocol::IGNORED_FIELDS: self.ignored,
                        });
                    }
                }
                self.inner.send(&ServerMessage::Reply { data });
            }
            other => self.inner.send(other),
        }
    }
}

pub fn naming_what_it_ignored(writer: &Arc<dyn Sink>, line: &str) -> Arc<dyn Sink> {
    let ignored = super::protocol::fields_not_read(line);
    match ignored.is_empty() {
        true => Arc::clone(writer),
        false => Arc::new(NamesIgnored {
            inner: Arc::clone(writer),
            ignored,
        }),
    }
}

pub const NOT_ATTACHED: &str = "This connection is not attached to that session. Attach first, \
     or send this from the terminal that is.";

pub const NOT_WATCHING: &str = "This page is not watching that session, so it cannot act on it \
     or read what is in it. Open the session in this page first, or send this from the terminal \
     that is attached to it.";

use crate::daemon::registry::CLIENT_LEFT as LEFT;

pub const EVENTS_REPLAYED: usize = 400;

struct Tail {
    file: (u64, u64),
    through: u64,
    check: Vec<u8>,
    from: u64,
    older: usize,
    unreadable: usize,
    kept: std::collections::VecDeque<serde_json::Value>,
}

const TAILS_HELD: usize = 8;

fn tails() -> std::sync::MutexGuard<'static, std::collections::HashMap<std::path::PathBuf, Tail>> {
    static HELD: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Tail>>> = std::sync::OnceLock::new();
    HELD.get_or_init(Default::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn still_the_log_it_read(file: &mut std::fs::File, held: &Tail, from: u64) -> bool {
    use std::io::{Read, Seek};
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = file.metadata() else { return false };
    if held.from != from || (meta.dev(), meta.ino()) != held.file || meta.len() < held.through {
        return false;
    }
    let mut seen = vec![0u8; held.check.len()];
    file.seek(std::io::SeekFrom::Start(held.through - held.check.len() as u64)).is_ok()
        && file.read_exact(&mut seen).is_ok()
        && seen == held.check
}

pub fn redacted_events_for_a_page(layout: &crate::storage::Layout, session: &str, from: u64) -> std::io::Result<serde_json::Value> {
    let redactor = crate::chronicle::steps::the_sessions_redactor(layout, session).map_err(|why| std::io::Error::other(why.told()))?;
    let mut answer = events_for_a_page(&layout.session_events(session), from)?;
    if let Some(events) = answer.get_mut("events").and_then(serde_json::Value::as_array_mut) {
        for event in events {
            if let Some(payload) = event.get_mut("payload").and_then(serde_json::Value::as_object_mut) {
                crate::sandbox::redaction::redact_payload(&redactor, payload);
            }
        }
    }
    Ok(answer)
}

pub fn events_for_a_page(path: &std::path::Path, from: u64) -> std::io::Result<serde_json::Value> {
    use std::io::{BufRead, Read, Seek};
    use std::os::unix::fs::MetadataExt;
    let mut file = match crate::storage::atomic::open_regular_file(path, false) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(serde_json::json!({"events": [], "older": 0, "unreadable": 0}));
        }
        Err(err) => return Err(err),
    };
    let meta = file.metadata()?;
    let fresh = Tail {
        file: (meta.dev(), meta.ino()),
        through: 0,
        check: Vec::new(),
        from,
        older: 0,
        unreadable: 0,
        kept: std::collections::VecDeque::new(),
    };
    let held = tails().remove(path);
    let mut tail = match held {
        Some(held) if still_the_log_it_read(&mut file, &held, from) => held,
        _ => fresh,
    };
    file.seek(std::io::SeekFrom::Start(tail.through))?;
    let mut reader = std::io::BufReader::new(file);
    let mut raw: Vec<u8> = Vec::new();
    loop {
        raw.clear();
        let read = reader.read_until(b'\n', &mut raw)?;
        if read == 0 || raw.last() != Some(&b'\n') {
            break;
        }
        tail.through += read as u64;
        raw.pop();
        let line = String::from_utf8_lossy(&raw);
        if line.trim().is_empty() {
            continue;
        }
        let value = match serde_json::from_str::<serde_json::Value>(&line) {
            Ok(value) if value.is_object() => value,
            _ => {
                tail.unreadable += 1;
                continue;
            }
        };
        let Some(seq) = value.get("seq").and_then(serde_json::Value::as_u64) else {
            tail.unreadable += 1;
            continue;
        };
        if seq >= from {
            tail.kept.push_back(value);
            if tail.kept.len() > EVENTS_REPLAYED {
                tail.kept.pop_front();
                tail.older += 1;
            }
        }
    }
    let mut file = reader.into_inner();
    let back = tail.through.min(64);
    tail.check = vec![0u8; back as usize];
    file.seek(std::io::SeekFrom::Start(tail.through - back))?;
    file.read_exact(&mut tail.check)?;
    let cache = path.with_file_name("cache");
    let events = tail.kept.iter().cloned().map(|value| whole_again(&cache, value)).collect();
    let mut answer = serde_json::json!({
        "older": tail.older,
        "unreadable": tail.unreadable,
    });
    answer["events"] = serde_json::Value::Array(events);
    let mut held = tails();
    if held.len() >= TAILS_HELD {
        held.clear();
    }
    held.insert(path.to_path_buf(), tail);
    Ok(answer)
}

fn whole_again(cache: &std::path::Path, value: serde_json::Value) -> serde_json::Value {
    let payload = &value["payload"];
    let referenced = payload.get("args_blob_hash").is_some()
        || payload.get("provider_content_blob_hash").is_some()
        || payload.get("tool_calls").and_then(serde_json::Value::as_array).is_some_and(|calls| {
            calls.iter().any(|call| call.get("args_blob_hash").is_some())
        });
    if !referenced && payload.get("storage").and_then(serde_json::Value::as_str) != Some("spilled") {
        return value;
    }
    let Ok(mut event) = crate::events::Event::from_json(&value.to_string()) else {
        return value;
    };
    crate::events::log::hydrate_arguments_for_display_in(cache, &mut event);
    serde_json::from_str(&crate::events::log::restored_in(cache, &event).to_json()).unwrap_or(value)
}

pub const MOST_BYTES_IN_A_MESSAGE: usize = super::dashboard::MAX_ATTACHMENT_BYTES * 2 + 64 * 1024;

pub const TOO_LONG: &str = "That message is longer than this daemon reads in one line. A message \
     carries a file as hex, so the longest legitimate one is a little over twice \
     the attachment ceiling; anything longer is not a message this daemon can \
     answer, and it is refused rather than read to its end.";

enum Taken {
    Line(String),
    Ended,
    TooLong,
}

fn take_a_bounded_line<R: Read>(reader: &mut BufReader<R>) -> Taken {
    let mut held: Vec<u8> = Vec::new();
    let read = std::io::Read::take(reader.by_ref(), MOST_BYTES_IN_A_MESSAGE as u64 + 1)
        .read_until(b'\n', &mut held);
    match read {
        Ok(0) => Taken::Ended,
        Ok(_) if held.last() != Some(&b'\n') && held.len() > MOST_BYTES_IN_A_MESSAGE => {
            Taken::TooLong
        }
        Ok(_) => match String::from_utf8(held) {
            Ok(line) => Taken::Line(line),
            Err(_) => Taken::Ended,
        },
        Err(_) => Taken::Ended,
    }
}
const TAKEN_OVER: &str = "detached from another shell";
const HANDED_OVER: &str = "the terminal that held control was detached";
pub const NO_TERMINAL: &str = "no terminal was attached";
const ENDED_BEFORE_IT_LEFT: &str = "the session ended before this terminal left";

fn note_the_kill_reason(registry: &Registry, session_id: &str, reason: &str) {
    crate::daemon::log::note(
        &crate::storage::Layout::at(registry.home()),
        &format!("session={session_id} killed by the operator, who gave the reason: {reason}"),
    );
}

pub fn serve(stream: UnixStream, registry: Registry, mcp: Arc<crate::mcp::listen::Control>) {
    let stores = Arc::new(crate::storage::stores::Roots::under_home(
        &crate::storage::Layout::at(registry.home()),
    ));
    serve_with_stores(
        stream,
        registry,
        mcp,
        stores,
        crate::storage::perms::Policy::configured_for_operator(),
    );
}

pub fn serve_with_stores(
    stream: UnixStream,
    registry: Registry,
    mcp: Arc<crate::mcp::listen::Control>,
    stores: Arc<crate::storage::stores::Roots>,
    policy: crate::storage::perms::Policy,
) {
    serve_peer(stream, registry, mcp, stores, policy, String::new());
}

pub fn serve_peer(
    stream: UnixStream,
    registry: Registry,
    mcp: Arc<crate::mcp::listen::Control>,
    stores: Arc<crate::storage::stores::Roots>,
    policy: crate::storage::perms::Policy,
    peer: String,
) {
    let Ok(read_half) = stream.try_clone() else {
        return;
    };
    let writer = Arc::new(Writer::new(stream));
    let downstream: Arc<dyn Sink> = Arc::clone(&writer) as Arc<dyn Sink>;
    let mut attachment = Attachment::on_the_control_socket_of(peer);
    let mut spoken = false;

    let mut reader = BufReader::new(read_half);
    loop {
        let line = match take_a_bounded_line(&mut reader) {
            Taken::Line(line) => line,
            Taken::Ended => break,
            Taken::TooLong => {
                writer.send(&ServerMessage::Error {
                    message: TOO_LONG.to_string(),
                });
                break;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        let line = match super::project_ids::with_the_folder_of_its_id(registry.home(), &line) {
            Ok(line) => line,
            Err(message) => {
                writer.send(&ServerMessage::Error { message });
                continue;
            }
        };
        match ClientMessage::parse(&line) {
            Ok(message) => {
                match super::protocol::reported_terminal(&line) {
                    Ok(Some(terminal)) => writer.terminal.store(terminal, std::sync::atomic::Ordering::SeqCst),
                    Ok(None) => {},
                    Err(message) => {
                        writer.send(&ServerMessage::Error { message });
                        continue;
                    }
                }
                if !spoken {
                    spoken = true;
                    if let Some(notice) = registry.take_recovery_notice() {
                        writer.send(&ServerMessage::Notice { message: notice });
                    }
                }
                handle(
                    &message,
                    &registry,
                    &mcp,
                    &stores,
                    policy,
                    &naming_what_it_ignored(&downstream, &line),
                    &mut attachment,
                )
            }
            Err(why) => writer.send(&ServerMessage::Error {
                message: super::protocol::a_message_that_could_not_be_read(&why),
            }),
        }
        writer.holds_for(attachment.session_id.as_deref().zip(attachment.client_id), registry.home());
        if writer.is_gone() {
            break;
        }
    }

    attachment.leave(&registry);
}

fn the_pages_control(registry: &Registry, attachment: &Attachment, session_id: &str) -> Result<Option<u64>, String> {
    match attachment.principal {
        Principal::ControlSocket => Ok(None),
        Principal::Page => {
            let client_id = attachment.held_for(session_id).ok_or(NOT_ATTACHED)?;
            registry.require_control(session_id, client_id)?;
            Ok(Some(client_id))
        }
    }
}

pub fn a_client_that_may_not_reach_it(
    attachment: &Attachment,
    message: &ClientMessage,
) -> Option<&'static str> {
    let Reach::APageMustBeWatching(session_id) = message.reaches() else {
        return None;
    };
    if session_id.is_empty() || attachment.is_watching(session_id) {
        return None;
    }
    match attachment.principal() {
        Principal::ControlSocket => None,
        Principal::Page => Some(NOT_WATCHING),
    }
}

pub(crate) const MOST_GENERATIONS: usize = 64;

pub fn reaches_what_the_watched_session_spawned(
    registry: &Registry,
    attachment: &Attachment,
    message: &ClientMessage,
) -> bool {
    let (ClientMessage::ChronicleSteps { session_id, .. }
    | ClientMessage::ChronicleEvent { session_id, .. }
    | ClientMessage::PermDecide { session_id, .. }) = message else {
        return false;
    };
    let Some(watched) = attachment.session_id.as_deref() else {
        return false;
    };
    let layout = crate::storage::Layout::at(registry.home());
    let mut at = session_id.clone();
    for _ in 0..MOST_GENERATIONS {
        let Some(parent) = crate::session::Meta::read(&layout, &at).and_then(|meta| meta.parent_session)
        else {
            return false;
        };
        if parent == watched {
            return true;
        }
        at = parent;
    }
    false
}

const STORE_READS: &[&str] = &[
    "list",
    "get",
    "search",
    "favorites",
    "categories",
    "read",
    "folders",
    "runs",
    "deliveries",
    "schedule.compose",
    "due",
    "between",
    "day",
    "next",
    "reminders",
    "notices",
];

const STORE_WRITES: &[&str] = &[
    "create",
    "update",
    "delete",
    "favorite",
    "use",
    "category.rename",
    "category.delete",
    "save",
    "move",
    "folder.create",
    "folder.delete",
    "enable",
    "confirm",
    "ignore",
    "snooze",
];

fn changes_the_store(action: &str) -> bool {
    STORE_WRITES.contains(&action) && !STORE_READS.contains(&action)
}

pub const CONFIGURATION_UNREADABLE: &str = "The configuration could not be read, so this cannot be answered from it";

pub(crate) fn configuration_refusal(why: &str) -> String {
    format!("{CONFIGURATION_UNREADABLE}. {}. The operator runs `resolute config check` on the daemon host and repairs the named configuration or access failure before retrying.", why.trim().trim_start_matches("error: ").trim_end_matches('.'))
}

fn the_operators_name(home: &std::path::Path) -> String {
    crate::config::load_for_the_daemon(home)
        .ok()
        .and_then(|held| {
            held.get("operator.name")
                .and_then(|entry| entry.node.as_str())
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(crate::cli::operator_name)
}

struct ASettingsWrite<'a> {
    announced: std::sync::MutexGuard<'a, Option<u64>>,
    before: u64,
}

fn a_settings_write(registry: &Registry) -> ASettingsWrite<'_> {
    let announced = registry.while_settings_are_written();
    let before = super::store_watch::config_fingerprint(registry.home());
    ASettingsWrite { announced, before }
}

fn tell_the_writer_and_every_page(writer: &Arc<dyn Sink>, registry: &Registry, mut written: ASettingsWrite<'_>, mut data: serde_json::Value, keys: Vec<String>) {
    let now = super::store_watch::config_fingerprint(registry.home());
    let nothing_else_pending = *written.announced == Some(written.before);
    *written.announced = Some(now);
    let revision = nothing_else_pending.then(|| super::store_watch::a_revision(now));
    if let (Some(revision), Some(answer)) = (&revision, data.as_object_mut()) {
        answer.insert("revision".to_string(), serde_json::Value::from(revision.clone()));
    }
    super::restart::after_save(registry, &mut data);
    writer.send(&ServerMessage::Reply { data });
    registry.pages_hear(&ServerMessage::SettingsChanged { keys, revision });
}

fn configuration(writer: &Arc<dyn Sink>, home: &std::path::Path) -> Option<crate::config::Config> {
    match crate::config::load_for_the_daemon(home) {
        Ok(loaded) => Some(loaded),
        Err(err) => {
            writer.send(&ServerMessage::Error {
                message: configuration_refusal(&err.to_string()),
            });
            None
        }
    }
}

pub fn a_destructive_answer_checked(
    registry: &Registry,
    session_id: &str,
    call_id: &str,
    answer: super::protocol::Answer,
    typed: Option<&str>,
    from: &str,
) -> Result<bool, String> {
    if answer == super::protocol::Answer::Deny
        || !registry.broker().outstanding(session_id).iter().any(|pending| pending.call_id == call_id && pending.needs_user_password)
    {
        return Ok(false);
    }
    let Some(typed) = typed.filter(|typed| !typed.is_empty()) else {
        return Err(format!("The request for call {call_id} requires the user password. The operator must re-enter it after reviewing the exact command shown."));
    };
    super::credentials::check_sign_in_password(registry.home(), typed, from).map(|()| true)
}

fn a_project_it_lists(registry: &Registry, given: &str) -> bool {
    let given = std::path::Path::new(given.trim());
    if !given.is_absolute() {
        return false;
    }
    std::fs::canonicalize(given).is_ok_and(|root| root == given && crate::projects::is_a_project(registry.home(), &root))
}

fn not_a_listed_project() -> String {
    format!(
        "That is not a project Resolute lists, so a page neither reads nor changes it, and nothing was done. Open the project from the Projects page; a folder becomes a project only when the operator makes it one with New project on the Projects page; a session started in it, or a `.resolute` folder in it, does not make it one. The manual says more under \"{}\".",
        crate::projects::WHEN_A_PAGE_CANNOT_READ_A_PROJECT
    )
}

fn where_a_page_change_came_from(writer: &Arc<dyn Sink>) -> String {
    writer.device().map(|id| format!("from device {id}")).unwrap_or_else(|| "from the page".to_string())
}

fn while_it_runs_say_so<T>(writer: &Arc<dyn Sink>, every: std::time::Duration, work: impl FnOnce() -> T) -> T {
    let finished = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut since = std::time::Instant::now();
            while !finished.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(100));
                if since.elapsed() >= every {
                    writer.send(&ServerMessage::Notice { message: "The wake is still running.".into() });
                    since = std::time::Instant::now();
                }
            }
        });
        let outcome = work();
        finished.store(true, std::sync::atomic::Ordering::SeqCst);
        outcome
    })
}

pub fn handle(
    message: &ClientMessage,
    registry: &Registry,
    mcp: &Arc<crate::mcp::listen::Control>,
    _stores: &Arc<crate::storage::stores::Roots>,
    policy: crate::storage::perms::Policy,
    writer: &Arc<dyn Sink>,
    attachment: &mut Attachment,
) {
    if let Some(refusal) = a_client_that_may_not_reach_it(attachment, message)
        && !reaches_what_the_watched_session_spawned(registry, attachment, message)
        && !reads_a_session_that_has_ended(registry, message)
    {
        writer.send(&ServerMessage::Error {
            message: refusal.to_string(),
        });
        return;
    }
    let sink: Arc<dyn Sink> = Arc::clone(writer);
    match message {
        ClientMessage::AgentWake { project_path, agent, source, args } => {
            if attachment.principal != Principal::ControlSocket {
                writer.send(&ServerMessage::Error { message: "This wake operation belongs to the operator's control socket. Use the page's session.start with the named agent instead; nothing was run.".into() });
                return;
            }
            let _worker = super::registry::WorkerRegistry::enter(registry.clone());
            let layout = crate::storage::Layout::at(registry.home());
            let outcome = while_it_runs_say_so(writer, crate::agents::wake::WAKE_KEEP_ALIVE, || crate::agents::wake::execute_remote(&layout, std::path::Path::new(project_path), agent, source, args, registry.broker()));
            match outcome {
                Ok(data) => writer.send(&ServerMessage::Reply { data }),
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::SessionStart {
            model,
            project_path,
            detach,
            task,
            asked,
            resume,
        } => {
            let _entry = match registry.admit_session_start(project_path, resume.as_deref(), model, asked, task.as_deref(), &sink) {
                Ok(entry) => entry,
                Err(why) => { writer.send(&ServerMessage::Error { message: why }); return; }
            };
            let first_client = if *detach {
                None
            } else {
                Some((View::Rendered, Arc::clone(&sink), 80, 24))
            };
            let started = match resume {
                Some(id) => registry.resume_asked(id, Some(model.as_str()).filter(|model| !model.is_empty()), first_client, asked),
                None => registry.start_asked(project_path, model, first_client, asked),
            };
            match started {
                Ok(id) => {
                    if attachment.principal == Principal::ControlSocket { attachment.started_session = Some(id.clone()); }
                    if !*detach {
                        attachment.session_id = Some(id.clone());
                        attachment.client_id = registry.first_client_id(&id);
                        if attachment.principal == Principal::ControlSocket
                            && let Some(client_id) = attachment.client_id
                        {
                            registry.starting_terminal(&id, client_id);
                        }
                    }
                    if let Some(task) = task.as_deref().filter(|task| !task.trim().is_empty())
                        && let Err(message) = registry.input_composed_from(&id, task, Some(Arc::clone(&sink)))
                    {
                        attachment.leave(registry);
                        if registry.state_and_last_turn(&id).and_then(|(state, _)| crate::session::state::State::parse(&state)).is_some_and(crate::session::state::State::is_terminal) {
                            writer.send(&ServerMessage::Error { message });
                            return;
                        }
                        let ended = match resume {
                            Some(_) => format!("Session {id} was resumed and is waiting for input; the task was not given to it."),
                            None => match registry.end(&id) {
                                Ok(_) => format!("The session it started, {id}, was ended rather than left waiting with no task."),
                                Err(why) => format!("The session it started, {id}, could not be ended ({why}); `resolute end {id}` ends it."),
                            },
                        };
                        writer.send(&ServerMessage::Error { message: format!("{message} {ended}") });
                        return;
                    }
                    let mut data = serde_json::json!({"session_id": id, "detached": detach});
                    if let Some(ahead) = registry.sessions_ahead_of(&id) {
                        data["queued_behind"] = serde_json::json!(ahead);
                        data["admission_notice"] = serde_json::json!(registry.admission_notice(&id));
                    }
                    writer.send(&ServerMessage::Reply { data });
                }
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::SessionAttach {
            session_id,
            view,
            cols,
            rows,
        } => {
            let client_id = attachment.held_for(session_id).unwrap_or_else(|| registry.next_client_id());
            match registry.attach_as(
                session_id,
                client_id,
                *view,
                sink,
                *cols,
                *rows,
                crate::daemon::registry::Remedy::Command,
            ) {
                Ok(_role) => {
                    attachment.session_id = Some(session_id.clone());
                    attachment.client_id = Some(client_id);
                    if attachment.started_session.as_deref() == Some(session_id) {
                        registry.starting_terminal(session_id, client_id);
                        attachment.started_session = None;
                    }
                }
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::Keys { session_id, bytes, typed } => {
            attachment.keys_sent += bytes.len() as u64;
            let Some(client_id) = attachment.held_for(session_id) else {
                writer.send(&ServerMessage::Error {
                    message: NOT_ATTACHED.to_string(),
                });
                return;
            };
            match registry.keys_relayed(session_id, client_id, bytes, *typed) {
                Ok(()) => attachment.input_through = registry.input_received(session_id).unwrap_or(attachment.input_through),
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::Answer { session_id, text, secret, question } => {
            let Some(client_id) = attachment.held_for(session_id) else {
                writer.send(&ServerMessage::Error {
                    message: NOT_ATTACHED.to_string(),
                });
                return;
            };
            let kept = if *secret { " The secret was not sent anywhere and was not kept." } else { "" };
            let message = match registry.answer_the_open_question(session_id, client_id, text, *secret, *question) {
                Ok(()) => return,
                Err(super::registry::Unanswered::NotAsking) => format!(
                    "Session {session_id} is no longer asking the question this answers, so the answer was not sent: it would have reached the model as a new message.{kept}"
                ),
                Err(super::registry::Unanswered::NotThisQuestion) => format!(
                    "Session {session_id} has asked another question since this answer was typed, so the answer was not sent: it would have answered a question it was not written for. Read the question it asks now and answer that.{kept}"
                ),
                Err(super::registry::Unanswered::NotForASecret) => format!(
                    "Session {session_id} is asking a question that does not take a secret, so the secret was not sent.{kept}"
                ),
                Err(super::registry::Unanswered::Refused(message)) => message,
            };
            writer.send(&ServerMessage::Error { message });
        }
        ClientMessage::Input { session_id, text, input_id } => {
            let Some(client_id) = attachment.held_for(session_id) else {
                writer.send(&ServerMessage::Error {
                    message: NOT_ATTACHED.to_string(),
                });
                return;
            };
            match registry.input_identified(session_id, client_id, text, input_id.as_deref()) {
                Ok(()) if attachment.principal == Principal::ControlSocket => {
                    registry.now_held_by(session_id, serde_json::json!({"kind": "machine"}));
                }
                Ok(()) => {}
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::TurnStop { session_id } => {
            let Some(client_id) = attachment.held_for(session_id) else {
                writer.send(&ServerMessage::Error {
                    message: NOT_ATTACHED.to_string(),
                });
                return;
            };
            match registry.stop_the_turn(session_id, client_id) {
                Ok(()) => writer.send(&ServerMessage::Reply {
                    data: serde_json::json!({"stopped": session_id}),
                }),
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::ControlTake { session_id } => {
            let Some(client_id) = attachment.held_for(session_id) else {
                writer.send(&ServerMessage::Error {
                    message: NOT_ATTACHED.to_string(),
                });
                return;
            };
            match registry.take_control(session_id, client_id) {
                Ok(()) => writer.send(&ServerMessage::Reply {
                    data: serde_json::json!({"in_control": session_id}),
                }),
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::Resize {
            session_id,
            cols,
            rows,
        } => {
            if attachment.held_for(session_id).is_some_and(|client_id| registry.interactive_client_id(session_id) == Some(client_id)) {
                registry.resize(session_id, *cols, *rows);
            }
        }
        ClientMessage::PermDecide {
            session_id,
            call_id,
            answer,
            typed,
            reason,
        } => match a_destructive_answer_checked(registry, session_id, call_id, *answer, typed.as_deref(), &attachment.where_a_password_is_typed()).and_then(|verified| registry.decide_verified(
            session_id,
            call_id,
            *answer,
            &attachment.decided_by(),
            if verified { None } else { typed.as_deref() },
            reason.as_deref(),
            verified,
        )) {
            Ok(()) => writer.send(&ServerMessage::Reply {
                data: serde_json::json!({"decided": answer.as_str(), "call_id": call_id}),
            }),
            Err(message) => writer.send(&ServerMessage::Error { message }),
        },
        ClientMessage::Detach { session_id } if attachment.a_terminal_attached_to(session_id) && registry.ended_state_of(session_id).is_some() => {
            let state = registry.ended_state_of(session_id).map(|state| state.as_str()).unwrap_or_default();
            attachment.session_id = None;
            attachment.client_id = None;
            writer.send(&ServerMessage::Closed {
                session_id: session_id.clone(),
                state: state.to_string(),
                reason: ENDED_BEFORE_IT_LEFT.to_string(),
            });
        }
        ClientMessage::Detach { session_id } => match registry.require_live(session_id) {
            Ok(()) => {
                let mine = attachment.held_for(session_id);
                if mine.is_none()
                    && attachment.principal == Principal::Page
                    && let Some(level) = writer.remote_level(registry.home()).filter(|level| *level < super::levels::Level::Write)
                {
                    return writer.send(&ServerMessage::Error {
                        message: super::levels::refused_for(level, super::levels::Level::Write, "detaching another client from a session"),
                    });
                }
                let target = mine.or_else(|| registry.interactive_client_id(session_id));
                let reason = if mine.is_some() { LEFT } else { TAKEN_OVER };
                let removed = target
                    .is_some_and(|client_id| registry.detach_client(session_id, client_id, reason));

                if mine.is_some() {
                    attachment.session_id = None;
                    attachment.client_id = None;
                    if removed {
                        return;
                    }
                }
                writer.send(&ServerMessage::Closed {
                    session_id: session_id.clone(),
                    state: "detached".to_string(),
                    reason: if removed { HANDED_OVER } else { NO_TERMINAL }.to_string(),
                });
            }
            Err(message) => writer.send(&ServerMessage::Error { message }),
        },
        ClientMessage::End { session_id } => match registry.end(session_id) {
            Ok(timing) => writer.send(&ServerMessage::Reply {
                data: serde_json::json!({"ended": session_id, "closing": timing.as_str()}),
            }),
            Err(message) => writer.send(&ServerMessage::Error { message }),
        },
        ClientMessage::GrantRevoke {
            session_id,
            grant_id,
        } => match registry.revoke_grant(session_id, grant_id, &attachment.decided_by()) {
            Ok(()) => writer.send(&ServerMessage::Reply {
                data: serde_json::json!({"revoked": grant_id}),
            }),
            Err(message) => writer.send(&ServerMessage::Error { message }),
        },
        ClientMessage::Kill {
            session_id,
            force,
            reason,
        } => match registry.kill_saying(session_id, *force, reason.as_deref()) {
            Ok(crate::daemon::registry::WhatTheKillDid::StoppedIt) => {
                if let Some(reason) = reason {
                    note_the_kill_reason(registry, session_id, reason);
                }
                writer.send(&ServerMessage::Reply {
                    data: serde_json::json!({"killed": session_id}),
                })
            }
            Ok(crate::daemon::registry::WhatTheKillDid::AbandonedIt { was }) => {
                if let Some(reason) = reason {
                    note_the_kill_reason(registry, session_id, reason);
                }
                writer.send(&ServerMessage::Reply {
                    data: serde_json::json!({"killed": session_id, "abandoned_from": was.as_str()}),
                })
            }
            Err(message) => writer.send(&ServerMessage::Error { message }),
        },
        ClientMessage::List { all } => {
            let layout = crate::storage::Layout::at(registry.home());
            let (sessions, unreadable) =
                super::sessionctl::session_rows_and_unread(&layout, registry, *all);
            writer.send(&ServerMessage::Reply {
                data: serde_json::json!({
                    "sessions": sessions,
                    "unreadable": unreadable,
                    "marks_unread": super::sessionctl::marks_unread(&layout),
                }),
            })
        }
        ClientMessage::Latest { project_path } => writer.send(&ServerMessage::Reply {
            data: serde_json::json!({
                "session_id": registry.latest_for_project(project_path),
            }),
        }),
        ClientMessage::DaemonStatus => writer.send(&ServerMessage::Reply {
            data: registry.what_the_daemon_is_doing(),
        }),
        ClientMessage::Version => writer.send(&ServerMessage::Reply {
            data: serde_json::json!({"version": env!("CARGO_PKG_VERSION"), "source": crate::license::offer_json()}),
        }),
        ClientMessage::AgentSessions { agent } => writer.send(&ServerMessage::Reply {
            data: serde_json::json!({
                "open": crate::agents::inflight::sessions_open(agent),
            }),
        }),
        ClientMessage::Dashboard => match super::dashboard::serving_at() {
            Some(live) => writer.send(&ServerMessage::Reply {
                data: serde_json::json!({
                    "url": live.launch_url(),
                    "bind": live.bind,
                    "port": live.port,
                    "how": live.how.as_str(),
                    "home": live.home.map(|address| address.to_string()),
                    "home_unfound": super::dashboard::why_not_on_the_home_network(),
                    "fingerprint": live.fingerprint,
                    "reissued": live.reissued,
                }),
            }),
            None => writer.send(&ServerMessage::Error {
                message: match super::dashboard::why_not_serving() {
                    Some(why) => format!("The dashboard is not serving: {why}"),
                    None => "The dashboard is not serving. Set `[dashboard] enabled = true` \
                             and restart the daemon, or check the daemon log for why the \
                             listener refused to bind."
                        .to_string(),
                },
            }),
        },
        ClientMessage::Status { session_id } => match registry.status(session_id) {
            Ok(mut data) => {
                if attachment.held_for(session_id).is_some()
                    && let Some(object) = data.as_object_mut()
                {
                    object.insert("input_sent".into(), serde_json::json!(attachment.keys_sent));
                    object.insert("input_through".into(), serde_json::json!(attachment.input_through));
                }
                writer.send(&ServerMessage::Reply { data })
            }
            Err(message) if attachment.a_terminal_attached_to(session_id) => writer.send(&ServerMessage::Reply {
                data: match registry.ended_state_of(session_id) {
                    Some(state) => serde_json::json!({"session_id": session_id, "state": state.as_str(), "worker_running": false}),
                    None => serde_json::json!({"session_id": session_id, "worker_running": false, "not_running": message}),
                },
            }),
            Err(message) => writer.send(&ServerMessage::Error { message }),
        },
        ClientMessage::McpReconnect { session_id, server } => {
            if let Err(message) = the_pages_control(registry, attachment, session_id) {
                return writer.send(&ServerMessage::Error { message });
            }
            match registry.reconnect_mcp(session_id, server, std::time::Duration::from_secs(60)) {
                Ok(data) => writer.send(&ServerMessage::Reply { data }),
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::StoreCall { store, action, args } if store.as_str() == crate::memory::identity::STORE => {
            match crate::memory::identity::dispatch(&crate::storage::Layout::at(registry.home()), action, args) {
                Ok(data) => writer.send(&ServerMessage::Reply { data }),
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::StoreCall { store, action, args } if store.as_str() == super::smart_devices::STORE => {
            match super::smart_devices::dispatch(registry.home(), policy, action, args) {
                Ok(data) => writer.send(&ServerMessage::Reply { data }),
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::StoreCall {
            store,
            action,
            args,
        } => match crate::storage::stores::Store::parse(store) {
            Some(named) => {
                let call = super::stores::Call {
                    store: named,
                    action,
                    args,
                };
                let kept_now = match stores_now(registry, named) {
                    Ok(roots) => roots,
                    Err(message) => {
                        writer.send(&ServerMessage::Error { message });
                        return;
                    }
                };
                let ended = match super::automate::a_delete_ends_the_run_it_removes(&kept_now, policy, registry, named, action, args) {
                    Ok(ended) => ended,
                    Err(message) => {
                        writer.send(&ServerMessage::Error { message });
                        return;
                    }
                };
                let dispatched = super::stores::dispatch(&kept_now, policy, &call);
                let sessions_ended = ended.map(|ended| ended.sessions).unwrap_or_default();
                match dispatched {
                    Ok(mut data) => {
                        if named == crate::storage::stores::Store::Automations && action == "get"
                            && data["mode"].as_str().is_none_or(|mode| mode.trim().is_empty())
                        {
                            match super::automate::mode_for_next_run(registry.home()) {
                                Ok(mode) => data["inherited_mode"] = serde_json::json!(mode),
                                Err(message) => {
                                    data["inherited_mode"] = serde_json::json!(format!("unknown: {message}"));
                                    data["mode_unreadable"] = serde_json::json!(true);
                                }
                            }
                        }
                        if !sessions_ended.is_empty() {
                            data["sessions_ended"] = serde_json::json!(sessions_ended);
                        }
                        writer.send(&ServerMessage::Reply { data });
                        if changes_the_store(action) {
                            registry.pages_hear(&ServerMessage::StoreChanged {
                                store: named.key().to_string(),
                            });
                        }
                    }
                    Err(message) => writer.send(&ServerMessage::Error { message }),
                }
            }
            None => writer.send(&ServerMessage::Error {
                message: format!(
                    "`{store}` is not a store. The four are {}.",
                    crate::storage::stores::ALL
                        .iter()
                        .map(|s| s.key())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            }),
        },
        ClientMessage::Modes { session_id } => {
            let layout = crate::storage::Layout::at(registry.home());
            let active = if session_id.is_empty() {
                Vec::new()
            } else {
                match registry.status(session_id) {
                    Ok(row) => super::modeswitch::active_modes(&row),
                    Err(message) => {
                        writer.send(&ServerMessage::Error { message });
                        return;
                    }
                }
            };
            let (installed, unreadable) = super::modeswitch::installed_and_not_loaded(&layout);
            writer.send(&ServerMessage::Reply {
                data: serde_json::json!({
                    "installed": installed,
                    "active": active,
                    "unreadable": unreadable,
                }),
            });
        }
        ClientMessage::RebelOn { session_id, typed } => {
            if let Err(message) = the_pages_control(registry, attachment, session_id) {
                return writer.send(&ServerMessage::Error { message });
            }
            let operator = writer.device().map(|id| format!("device {id}")).unwrap_or_else(|| attachment.decided_by());
            match registry.turn_rebel_on(session_id, typed, &operator) {
                Ok(confirmation) => writer.send(&ServerMessage::Reply { data: serde_json::json!({"confirmation":confirmation,"kind":"rebel_confirmed"}) }),
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::ModeSet {
            session_id,
            mode,
            activate,
        } => {
            let layout = crate::storage::Layout::at(registry.home());
            let controlling = match the_pages_control(registry, attachment, session_id) {
                Ok(controlling) => controlling,
                Err(message) => return writer.send(&ServerMessage::Error { message }),
            };
            let operator = writer.device().map(|id| format!("device {id}")).unwrap_or_else(|| attachment.decided_by());
            let send = |command: &str| match controlling {
                Some(client_id) => registry.input(session_id, client_id, command),
                None => registry.input_the_daemon_composed_by(session_id, command, &operator),
            };
            match super::modeswitch::switch_mode_sending(registry, &layout, session_id, mode, *activate, &operator, &send) {
                Ok(data) => writer.send(&ServerMessage::Reply { data }),
                Err(refusal) => writer.send(&ServerMessage::Error {
                    message: refusal.told(),
                }),
            }
        }
        ClientMessage::SessionGrants { session_id } => {
            let layout = crate::storage::Layout::at(registry.home());
            match crate::cli::grants_cmd::session_grants(&layout, session_id) {
                Ok(data) => writer.send(&ServerMessage::Reply { data }),
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::SessionEvents {
            session_id,
            from_seq,
        } => {
            let layout = crate::storage::Layout::at(registry.home());
            match redacted_events_for_a_page(&layout, session_id, from_seq.unwrap_or(0)) {
                Ok(data) => writer.send(&ServerMessage::Reply { data }),
                Err(err) => writer.send(&ServerMessage::Error {
                    message: format!(
                        "The events of session {session_id} cannot be read, so the page \
                         has nothing to show of what happened before it opened: {err}"
                    ),
                }),
            }
        }
        ClientMessage::ChronicleSteps { session_id, from_seq, limit, gaps } => {
            let layout = crate::storage::Layout::at(registry.home());
            let (from, most) = crate::chronicle::steps::steps_asked_for(*from_seq, *limit);
            match crate::chronicle::steps::steps(&layout, session_id, from, most, *gaps) {
                Ok(data) => writer.send(&ServerMessage::Reply { data }),
                Err(refusal) => writer.send(&ServerMessage::Error { message: refusal.told() }),
            }
        }
        ClientMessage::ChronicleEvent { session_id, seq } => {
            let layout = crate::storage::Layout::at(registry.home());
            match crate::chronicle::steps::one_event(&layout, session_id, *seq) {
                Ok(data) => writer.send(&ServerMessage::Reply { data }),
                Err(refusal) => writer.send(&ServerMessage::Error { message: refusal.told() }),
            }
        }
        ClientMessage::Projects => {
            let layout = crate::storage::Layout::at(registry.home());
            let (projects, unreadable) = super::sessionctl::project_rows_and_unread(&layout, registry);
            let listed = super::project_ids::keyed_by_id(registry.home(), projects);
            let (mut projects, mut history, copies) = (listed.projects, listed.history, listed.copies);
            for row in &mut history {
                if let Some(root) = row.get("path").and_then(serde_json::Value::as_str).map(std::path::PathBuf::from) {
                    row["name"] = serde_json::json!(root.file_name().map_or_else(|| root.display().to_string(), |name| name.to_string_lossy().to_string()));
                }
            }
            for row in &mut projects {
                let Some(root) = row.get("path").and_then(serde_json::Value::as_str).map(std::path::PathBuf::from) else { continue };
                row["name"] = serde_json::json!(crate::projects::the_project_name(&root));
                if row.get("exists").and_then(serde_json::Value::as_bool) == Some(true) {
                    row["board"] = crate::projects::in_brief(registry.home(), &root);
                    row["template"] = serde_json::json!(crate::projects::template_of(&root));
                }
            }
            writer.send(&ServerMessage::Reply {
                data: serde_json::json!({
                    "projects": projects,
                    "history": history,
                    "copies": copies,
                    "move_held": super::project_ids::THE_MOVE_IS_HELD,
                    "unreadable": unreadable,
                    "not_its_folder": crate::projects::identity::not_its_folder_any_more(registry.home()).unwrap_or_default().iter().map(|(id, folder)| serde_json::json!({"id": id.id_text(), "path": folder.display().to_string(), "said": crate::projects::identity::a_folder_not_its_own_said(id, folder)})).collect::<Vec<_>>(),
                    "needs_the_operator": crate::projects::identity::needing_the_operator(registry.home()).unwrap_or_default().iter().map(|needs| serde_json::json!({"id": needs.id.id_text(), "path": needs.folder.display().to_string(), "identity": needs.token, "seen": needs.seen.iter().map(|folder| folder.display().to_string()).collect::<Vec<_>>(), "said": crate::projects::identity::a_hold_said(needs)})).collect::<Vec<_>>(),
                    "projects_file": crate::projects::the_projects_listed(registry.home()).err(),
                    "set_aside_file": crate::projects::removed_projects(registry.home()).err().or_else(|| crate::projects::closed_projects(registry.home()).err()),
                }),
            });
        }
        ClientMessage::ProjectBoard { .. }
        | ClientMessage::ProjectAdd { .. }
        | ClientMessage::ProjectAssign { .. }
        | ClientMessage::ProjectCheck { .. }
        | ClientMessage::ProjectNote { .. }
        | ClientMessage::ProjectReport { .. }
        | ClientMessage::ProjectLog { .. } => {
            let Some((action, project_path, args)) = message.project_action() else {
                return;
            };
            let from_a_page = attachment.principal == Principal::Page;
            if from_a_page && !a_project_it_lists(registry, project_path) {
                writer.send(&ServerMessage::Error { message: not_a_listed_project() });
                return;
            }
            let served = crate::projects::project_folder(project_path).and_then(|root| {
                crate::projects::not_the_data_root(&root, registry.home())?;
                let known = registry.is_a_project_it_knows(&root);
                if known {
                    registry.board_read(&root);
                }
                let live = registry.project_live(&root);
                let seal = crate::projects::Seal::of_data_root(registry.home())?;
                crate::projects::serve_action(
                    registry.home(),
                    action,
                    &root,
                    args,
                    &seal,
                    &crate::projects::Who::person(&the_operators_name(registry.home())),
                    &live,
                    crate::projects::log_clock_now(),
                    if from_a_page { crate::projects::MOST_LOG_BYTES_A_PAGE_READS } else { crate::storage::atomic::MOST_RECORD_FILE_BYTES },
                )
                .map(|served| (root, served))
            });
            match served {
                Ok((root, mut served)) => {
                    if action == "board"
                        && let Some(project) = served.data.get_mut("project")
                    {
                        let coordinator = crate::projects::coordinator_of(registry.home(), &root);
                        project["coordinator_file"] = serde_json::json!(crate::projects::the_coordinator_recorded(registry.home(), &root).err());
                        let running = coordinator.as_deref().is_some_and(|id| a_coordinator_at_work(registry, id, &root));
                        project["coordinator"] = match coordinator {
                            Some(id) => {
                                let (state, failed) = registry
                                    .state_and_last_turn(&id)
                                    .map_or((serde_json::Value::Null, false), |(state, failed)| (serde_json::json!(state), failed));
                                serde_json::json!({
                                    "session_id": id,
                                    "running": running,
                                    "state": state,
                                    "last_turn_failed": failed,
                                })
                            }
                            None => serde_json::Value::Null,
                        };
                    }
                    if action == "report"
                        && let Some(sessions) = served.data.get("sessions").and_then(serde_json::Value::as_array).cloned()
                    {
                        let layout = crate::storage::Layout::at(registry.home());
                        let mut files: Vec<String> = Vec::new();
                        let mut files_truncated = false;
                        for session in sessions.iter().filter_map(serde_json::Value::as_str) {
                            if !session.starts_with("s_") || session.contains(['/', '.']) {
                                continue;
                            }
                            let written = crate::projects::files_a_session_wrote(&layout.session_events(session));
                            files_truncated |= written.truncated;
                            for file in written.files {
                                if !files.contains(&file) {
                                    if files.len() < crate::projects::FILES_SHOWN { files.push(file); }
                                    else { files_truncated = true; }
                                }
                            }
                        }
                        let written = serde_json::json!(crate::projects::WrittenFiles { files, truncated: files_truncated });
                        served.data["files"] = written["files"].clone();
                        served.data["files_truncated"] = written["files_truncated"].clone();
                    }
                    writer.send(&ServerMessage::Reply { data: served.data });
                    if served.changed {
                        registry.pages_hear(&ServerMessage::ProjectChanged {
                            project_path: root.display().to_string(),
                        });
                    }
                }
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::ProjectSettings { project_path } => {
            if attachment.principal == Principal::Page && !a_project_it_lists(registry, project_path) {
                writer.send(&ServerMessage::Error { message: not_a_listed_project() });
                return;
            }
            let read = crate::projects::project_folder(project_path)
                .and_then(|root| crate::projects::not_the_data_root(&root, registry.home()).map(|_| root))
                .map_err(crate::refusal::Refusal::of_the_caller)
                .and_then(|root| super::settings::project_values(&root).map(|rows| (root, rows)));
            match read {
                Ok((root, rows)) => writer.send(&ServerMessage::Reply {
                    data: serde_json::json!({"project_path": root.display().to_string(), "settings": rows}),
                }),
                Err(refusal) => writer.send(&ServerMessage::Error { message: refusal.told() }),
            }
        }
        ClientMessage::ProjectSettingSet { project_path, key, value } => {
            if attachment.principal == Principal::Page && !a_project_it_lists(registry, project_path) {
                writer.send(&ServerMessage::Error { message: not_a_listed_project() });
                return;
            }
            let written = crate::projects::project_folder(project_path)
                .and_then(|root| crate::projects::not_the_data_root(&root, registry.home()).map(|_| root))
                .and_then(|root| {
                    crate::projects::lifecycle::admit_into(registry.home(), &root, crate::projects::lifecycle::Entry::BoardWrite).map(|entering| (root, entering))
                })
                .map_err(crate::refusal::Refusal::of_the_caller)
                .and_then(|(root, _entering)| {
                    super::settings::write_to_the_project(&crate::storage::Layout::at(registry.home()), &root, key, value)
                        .map(|data| (root, data))
                });
            match written {
                Ok((root, data)) => {
                    let layout = crate::storage::Layout::at(registry.home());
                    let unkept = crate::security::trust_log::note_a_setting(
                        &layout,
                        key,
                        &match crate::security::trust_log::value_as_logged(&layout, key, value) {
                            Some(shown) => format!("was set to `{shown}` for the project at {} {}", root.display(), where_a_page_change_came_from(writer)),
                            None => format!("was set for the project at {} {}", root.display(), where_a_page_change_came_from(writer)),
                        },
                    );
                    crate::security::trust_log::tell_whoever_acted_if_unkept(unkept);
                    writer.send(&ServerMessage::Reply { data });
                    registry.pages_hear(&ServerMessage::ProjectChanged {
                        project_path: root.display().to_string(),
                    });
                }
                Err(refusal) => writer.send(&ServerMessage::Error { message: refusal.told() }),
            }
        }
        ClientMessage::ProjectAsk { project_path, text } => {
            if attachment.principal == Principal::Page && !a_project_it_lists(registry, project_path) {
                writer.send(&ServerMessage::Error { message: not_a_listed_project() });
                return;
            }
            let home = registry.home().to_path_buf();
            let asked = crate::projects::project_folder(project_path).and_then(|root| {
                crate::projects::not_the_data_root(&root, &home)?;
                if text.trim().is_empty() {
                    return Err("`text` is empty: say what you want done.".to_string());
                }
                let _entering = crate::projects::lifecycle::admit_into(&home, &root, crate::projects::lifecycle::Entry::Ask)?;
                let coordinator = crate::projects::coordinator::coordinators_held(&home)?;
                let recorded = coordinator.recorded(&root)?;
                let held = recorded.clone().filter(|id| a_coordinator_at_work(registry, id, &root));
                let held = match held {
                    Some(id)
                        if registry.status(&id).is_ok_and(|status| {
                            crate::projects::its_context_is_nearly_full(&status)
                                && status["state"] == crate::session::state::State::WaitingUserInput.as_str()
                        }) =>
                    {
                        let _ = registry.end(&id);
                        None
                    }
                    other => other,
                };
                if let Some(id) = held {
                    if registry.is_asking(&id) {
                        return Err(format!(
                            "The coordinator ({id}) is waiting on an answer to its own question, so this \
                             was not sent: it would have been taken as that answer. Open the coordinator \
                             and answer it, then ask again."
                        ));
                    }
                    registry.input_composed_from(&id, &crate::projects::operators_words(text), Some(Arc::clone(&sink)))?;
                    return Ok((root, id, false));
                }
                let seal = crate::projects::Seal::of_data_root(&home)?;
                let mut read = crate::projects::read_log(&root, &seal)?;
                if let Some(ended) = recorded
                    && let Some(said) = crate::projects::a_handoff_it_did_not_write(&read, &ended)
                {
                    crate::projects::append_record(
                        &root,
                        &seal,
                        &crate::projects::Who::the_daemon(),
                        crate::projects::Action::Note {
                            card: None,
                            text: said,
                            kind: crate::projects::NoteKind::Handoff,
                            options: Vec::new(),
                            to: None,
                            answers: None,
                        },
                        crate::projects::log_clock_now(),
                    )?;
                    read = crate::projects::read_log(&root, &seal)?;
                }
                let brief = crate::projects::coordinator_brief(&root, &read, text);
                let id = registry.start(&root.display().to_string(), None, None)?;
                if let Err(why) = registry.input_composed_from(&id, &brief, Some(Arc::clone(&sink))) {
                    let _ = registry.end(&id);
                    return Err(why);
                }
                if let Err(why) = coordinator.set(&root, &id) {
                    let _ = registry.end(&id);
                    return Err(why);
                }
                Ok((root, id, true))
            });
            match asked {
                Ok((root, id, started)) => {
                    writer.send(&ServerMessage::Reply {
                        data: serde_json::json!({"session_id": id, "started": started}),
                    });
                    registry.pages_hear(&ServerMessage::ProjectChanged {
                        project_path: root.display().to_string(),
                    });
                }
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::ProjectCreate { name, path, template } => {
            let Some(held) = configuration(writer, registry.home()) else {
                return;
            };
            let folder = crate::projects::projects_folder(
                registry.home(),
                held.get(crate::projects::PROJECTS_KEY).and_then(|entry| entry.node.as_str()),
            );
            let made = crate::projects::Template::template_named(template).and_then(|template| {
                match attachment.below_admin() {
                    true => crate::projects::create_project_without_reactivating(registry.home(), &folder, name.as_deref(), path.as_deref(), template),
                    false => crate::projects::create_project(registry.home(), &folder, name.as_deref(), path.as_deref(), template),
                }
            });
            match made {
                Ok((root, created)) => {
                    writer.send(&ServerMessage::Reply {
                        data: serde_json::json!({
                            "project_path": root.display().to_string(),
                            "created": created,
                        }),
                    });
                    registry.sessions_changed();
                }
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::ProjectCoordinator { project_path, session_id } => {
            if attachment.principal == Principal::Page && !a_project_it_lists(registry, project_path) {
                writer.send(&ServerMessage::Error { message: not_a_listed_project() });
                return;
            }
            let home = registry.home().to_path_buf();
            let made = crate::projects::project_folder(project_path).and_then(|root| {
                crate::projects::not_the_data_root(&root, &home)?;
                if registry.project_of_a_running_session(session_id).as_deref() != Some(root.as_path()) {
                    return Err(format!(
                        "Session {session_id} is not running in {}, so it cannot coordinate this project. Open a session in the project, then make that one the coordinator.",
                        root.display()
                    ));
                }
                crate::projects::make_coordinator(&home, &root, session_id).map(|()| root)
            });
            match made {
                Ok(root) => {
                    writer.send(&ServerMessage::Reply { data: serde_json::json!({"project_path": root.display().to_string(), "session_id": session_id}) });
                    registry.pages_hear(&ServerMessage::ProjectChanged { project_path: root.display().to_string() });
                }
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::ProjectClose { project_path }
        | ClientMessage::ProjectReopen { project_path }
        | ClientMessage::ProjectRemove { project_path }
        | ClientMessage::ProjectDeletePlan { project_path }
        | ClientMessage::ProjectDelete { project_path, .. } => {
            if attachment.principal == Principal::Page && !std::path::Path::new(project_path.trim()).is_absolute() {
                writer.send(&ServerMessage::Error {
                    message: format!(
                        "`{}` is not a full folder path, so nothing was changed. The page sends the full path of a project the Projects page lists; reload the Projects page, then act again.",
                        project_path.trim()
                    ),
                });
                return;
            }
            let home = registry.home().to_path_buf();
            let open_beneath = |root: &std::path::Path| registry.sessions_open_at_or_beneath(root);
            let open_around = |root: &std::path::Path| registry.sessions_open_at_or_around(root);
            let done = crate::projects::project_folder(project_path).and_then(|root| {
                crate::projects::not_the_data_root(&root, &home)?;
                let data = match message {
                    ClientMessage::ProjectClose { .. } => {
                        let closed = crate::projects::close_project(&home, &root, &open_beneath)?;
                        serde_json::json!({"project_path": root.display().to_string(), "closed": true, "changed": closed})
                    }
                    ClientMessage::ProjectReopen { .. } => {
                        crate::projects::reopen_project(&home, &root)?;
                        serde_json::json!({"project_path": root.display().to_string(), "closed": false})
                    }
                    ClientMessage::ProjectRemove { .. } => {
                        let share_deleted = crate::projects::remove_project(&home, &root, &open_beneath)?;
                        serde_json::json!({"project_path": root.display().to_string(), "removed": true, "folder_kept": true, "share_deleted": share_deleted})
                    }
                    ClientMessage::ProjectDeletePlan { .. } => {
                        let mut plan = crate::projects::what_delete_takes(&home, &root)?.to_json();
                        plan["sessions_open"] = serde_json::json!(registry.sessions_open_at_or_around(&root));
                        plan
                    }
                    ClientMessage::ProjectDelete { name, plan, .. } => {
                        let took = crate::projects::delete_project(&home, &root, name, plan, &open_around)?;
                        let mut said = took.to_json();
                        said["deleted"] = serde_json::json!(true);
                        said
                    }
                    _ => return Err("This is not a project lifecycle request.".to_string()),
                };
                Ok((root, data))
            });
            match done {
                Ok((root, data)) => {
                    let changed = !matches!(message, ClientMessage::ProjectDeletePlan { .. });
                    writer.send(&ServerMessage::Reply { data });
                    if changed {
                        registry.sessions_changed();
                        registry.pages_hear(&ServerMessage::ProjectChanged { project_path: root.display().to_string() });
                    }
                }
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::ProjectCopyNew { path, name } => match super::project_ids::a_new_project_of_the_copy(registry.home(), path, name) {
            Ok(data) => {
                let made = data["project_path"].as_str().unwrap_or_default().to_string();
                writer.send(&ServerMessage::Reply { data });
                registry.sessions_changed();
                registry.pages_hear(&ServerMessage::ProjectChanged { project_path: made });
            }
            Err(message) => writer.send(&ServerMessage::Error { message }),
        },
        ClientMessage::ProjectAccept { project_id, project_path, identity, password } => {
            if attachment.principal != Principal::Page {
                return writer.send(&ServerMessage::Error { message: super::project_ids::A_PASSWORD_ACT_IS_NOT_TAKEN_ON_THE_SOCKET.to_string() });
            }
            let home = registry.home().to_path_buf();
            let open_beneath = |root: &std::path::Path| registry.sessions_open_at_or_around(root);
            match super::project_ids::the_page_accepts_the_held_folder(&home, project_id, project_path, identity, (password, &attachment.where_a_password_is_typed()), &open_beneath, crate::projects::lifecycle::ENTRIES_DRAIN_WITHIN) {
                Ok(data) => {
                    let accepted = data["project_path"].as_str().unwrap_or_default().to_string();
                    writer.send(&ServerMessage::Reply { data });
                    registry.sessions_changed();
                    registry.pages_hear(&ServerMessage::ProjectChanged { project_path: accepted });
                }
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::ProjectMove { project_path, to, password } => {
            if attachment.principal != Principal::Page {
                return writer.send(&ServerMessage::Error { message: super::project_ids::A_PASSWORD_ACT_IS_NOT_TAKEN_ON_THE_SOCKET.to_string() });
            }
            let home = registry.home().to_path_buf();
            let open_beneath = |root: &std::path::Path| registry.sessions_open_at_or_around(root);
            let done = super::project_ids::move_the_project(&home, project_path, to, password, &attachment.where_a_password_is_typed(), &open_beneath, super::project_ids::THE_MOVE_IS_HELD);
            match done {
                Ok(said) => {
                    writer.send(&ServerMessage::Reply { data: said.reply });
                    registry.sessions_changed();
                    for path in [said.from, said.to] {
                        registry.pages_hear(&ServerMessage::ProjectChanged { project_path: path });
                    }
                }
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::Waiting => writer.send(&ServerMessage::Reply {
            data: serde_json::json!({
                "waiting": registry.waiting_for_someone(writer.device().as_deref()).iter().map(super::registry::Waiting::as_a_waiting_item).collect::<Vec<_>>(),
            }),
        }),
        ClientMessage::Canaries => {
            let held: std::collections::HashSet<String> = registry.list().iter().filter_map(|row| row.get("session_id").and_then(serde_json::Value::as_str).map(str::to_string)).collect();
            writer.send(&ServerMessage::Reply {
                data: super::canaries::the_canaries(&crate::storage::Layout::at(registry.home()), &|session| held.contains(session), &|session| registry.require_input_open(session).is_ok()),
            })
        }
        ClientMessage::CanaryAct { canary_id, action, through } => {
            let layout = crate::storage::Layout::at(registry.home());
            if attachment.principal == Principal::Page && matches!(action.as_str(), "stop" | "stop_job") {
                match super::canaries::the_session_it_watches_for(&layout, canary_id) {
                    Ok(session) if attachment.is_watching(&session) || registry.require_input_open(&session).is_err() => {}
                    Ok(_) => return writer.send(&ServerMessage::Error { message: NOT_WATCHING.to_string() }),
                    Err(_) if super::canaries::no_canary_is_filed_as(&layout, canary_id) => {
                        return writer.send(&ServerMessage::Error { message: format!("No canary `{canary_id}` is known here. The Canaries view lists the ones there are.") });
                    }
                    Err(_) => {
                        return writer.send(&ServerMessage::Error {
                            message: format!(
                                "Canary `{canary_id}`: its record could not be read, so the session this page must watch to stop it is not known, and nothing was stopped. `resolute canary list` on the machine shows what can be read of it; repair its record there, then stop it again."
                            ),
                        });
                    }
                }
            }
            match super::canaries::act_for_the_owner(&layout, policy, canary_id, action, through.as_deref()) {
                Ok(done) => writer.send(&ServerMessage::Reply { data: serde_json::json!({ "done": done }) }),
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::Plugins => {
            let layout = crate::storage::Layout::at(registry.home());
            let Some(held) = configuration(writer, registry.home()) else {
                return;
            };
            let loaded = Some(held);
            match crate::plugin::report::installed_or_refused(
                &layout,
                loaded.as_ref(),
                env!("CARGO_PKG_VERSION"),
            ) {
                Ok(plugins) => writer.send(&ServerMessage::Reply {
                    data: serde_json::json!({ "plugins": plugins }),
                }),
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::Skills => writer.send(&ServerMessage::Reply {
            data: crate::skills::report::installed_skills(&crate::storage::Layout::at(registry.home())),
        }),
        ClientMessage::CheckDirectory { path } => match super::workspace::check_for_session(registry.home(), path) {
            Ok(checked) => writer.send(&ServerMessage::Reply {
                data: serde_json::json!({
                    "path": checked.path,
                    "writable": checked.writable,
                }),
            }),
            Err(refusal) => writer.send(&ServerMessage::Error {
                message: refusal.told(),
            }),
        },
        ClientMessage::Providers => {
            let Some(held) = configuration(writer, registry.home()) else {
                return;
            };
            let loaded = Some(held);
            writer.send(&ServerMessage::Reply {
                data: super::models::offered(loaded.as_ref()),
            });
        }
        ClientMessage::BackupStatus | ClientMessage::BackupNow => {
            let result = (|| -> Result<serde_json::Value, String> {
                let config = crate::config::load_for_the_daemon(registry.home()).map_err(|e| configuration_refusal(&e.to_string()))?;
                if matches!(message, ClientMessage::BackupNow) {
                    let plan = super::backups::backup_plan_from_config(&config)?;
                    let epoch = crate::events::clock::epoch_from_iso8601(&crate::events::clock::now_iso8601()).ok_or("The daemon could not parse its own clock value. Nothing was run. The operator collects `resolute doctor` diagnostics and reports this fault to the Resolute maintainer.")?;
                    let result = super::backups::run_operator_backup(registry.home(), &plan, epoch, super::backups::backup_drive_free(&plan.folder)?)?;
                    return Ok(serde_json::json!({"snapshot": result.snapshot, "new_bytes": result.new_bytes, "notice": result.notice}));
                }
                super::backups::operator_backup_status(registry.home(), Some(&config))
            })();
            match result {
                Ok(data) => writer.send(&ServerMessage::Reply { data }),
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::BackupConfigure { enabled, time, days, keep, folder, max_size, password } => {
            let prepared = (|| -> Result<super::backups::PreparedBackup, String> {
                let plan = crate::backup::BackupPlan { enabled: *enabled, time: time.clone(), days: days.clone(), keep: usize::try_from(*keep).map_err(|_| "Backup keep is too large.")?, folder: crate::config::load::expand_home(folder), max_size: (*max_size != 0).then_some(*max_size) };
                super::backups::prepare_operator_backup(registry.home(), &plan, password, &attachment.where_a_password_is_typed())
            })();
            let result = prepared.and_then(|prepared| {
                let written = a_settings_write(registry);
                super::backups::keep_operator_backup(registry.home(), prepared).map(|()| written)
            });
            match result {
                Ok(written) => tell_the_writer_and_every_page(writer, registry, written, serde_json::json!({"saved": true}), vec!["backup.enabled".into(), "backup.time".into(), "backup.days".into(), "backup.keep".into(), "backup.folder".into(), "backup.max_size".into()]),
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::UpdateStatus => {
            let loaded = crate::config::load_for_the_daemon(registry.home()).ok();
            writer.send(&ServerMessage::Reply { data: super::updates::update_status(registry.home(), loaded.as_ref()) });
        }
        ClientMessage::UpdateInstall => {
            let layout = crate::storage::Layout::at(registry.home());
            let epoch = crate::events::clock::epoch_from_iso8601(&crate::events::clock::now_iso8601()).unwrap_or(0);
            match super::updates::install_now(registry.home(), &layout, epoch) {
                Ok(version) => writer.send(&ServerMessage::Reply { data: serde_json::json!({"installing": version}) }),
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::ProviderReach {
            provider,
            base_url,
            api_key,
        } => match super::models::reach_a_provider(crate::config::load_for_the_daemon(registry.home()).ok().as_ref(), provider, base_url, api_key) {
            Ok(data) => writer.send(&ServerMessage::Reply { data }),
            Err(refusal) => writer.send(&ServerMessage::Error {
                message: refusal.told(),
            }),
        },
        ClientMessage::ProviderSave {
            provider,
            base_url,
            api_key,
            create,
        } => {
            let layout = crate::storage::Layout::at(registry.home());
            let Some(held) = configuration(writer, registry.home()) else {
                return;
            };
            let loaded = Some(held);
            let written = a_settings_write(registry);
            let saved = if *create {
                super::models::keep_provider_choice(&layout, loaded.as_ref(), provider, base_url, api_key, true)
            } else {
                super::models::keep_the_choice(&layout, loaded.as_ref(), provider, base_url, api_key)
            };
            match saved {
                Ok(data) => tell_the_writer_and_every_page(writer, registry, written, data, Vec::new()),
                Err(refusal) => writer.send(&ServerMessage::Error {
                    message: refusal.told(),
                }),
            }
        }
        ClientMessage::AutomationTest { id } => {
            let cwd = std::env::current_dir().unwrap_or_default();
            let stores = &match stores_now(registry, crate::storage::stores::Store::Automations) {
                Ok(roots) => Arc::new(roots),
                Err(message) => {
                    writer.send(&ServerMessage::Error { message });
                    return;
                }
            };
            let now = crate::events::clock::now_iso8601();
            let Some(epoch) = crate::events::clock::epoch_from_iso8601(&now) else {
                writer.send(&ServerMessage::Error {
                    message: "The daemon cannot read its own clock, so it cannot \
                              record when the run started. Nothing was run. This is \
                              a fault in Resolute rather than in the automation; \
                              `resolute doctor` collects what to report."
                        .to_string(),
                });
                return;
            };
            match super::automate::on_request(
                stores,
                policy,
                registry,
                &cwd.display().to_string(),
                *id,
                epoch,
                None,
            ) {
                Ok(outcome) => {
                    writer.send(&ServerMessage::Reply {
                        data: serde_json::json!({
                            "outcome": outcome.line(),
                            "refused": matches!(
                                outcome,
                                super::automate::Outcome::Refused { .. } | super::automate::Outcome::Undelivered { .. } | super::automate::Outcome::Skipped { .. }
                            ),
                        }),
                    });
                    registry.pages_hear(&ServerMessage::StoreChanged {
                        store: crate::storage::stores::Store::Automations.key().to_string(),
                    });
                }
                Err(refusal) => writer.send(&ServerMessage::Error {
                    message: refusal.told(),
                }),
            }
        }
        ClientMessage::DeployTargets => {
            let Some(held) = configuration(writer, registry.home()) else {
                return;
            };
            let loaded = Some(held);
            let mut targets = super::deploy::where_it_can_send(loaded.as_ref()).as_array().cloned().unwrap_or_default();
            targets.extend(super::deploy::devices_it_can_hand_to(registry.home()));
            writer.send(&ServerMessage::Reply {
                data: serde_json::json!({ "targets": targets }),
            });
        }
        ClientMessage::Deploy {
            session_id,
            platform,
            destination,
        } => {
            if let Some(device) = platform.strip_prefix(super::deploy::A_DEVICE) {
                if let Err(message) = the_pages_control(registry, attachment, session_id) {
                    return writer.send(&ServerMessage::Error { message });
                }
                match registry.hand_to_a_device(session_id, device) {
                    Ok(label) => writer.send(&ServerMessage::Reply {
                        data: serde_json::json!({ "session_id": session_id, "handed_to": label }),
                    }),
                    Err(why) => writer.send(&ServerMessage::Error { message: why }),
                }
                return;
            }
            let layout = crate::storage::Layout::at(registry.home());
            let Some(held) = configuration(writer, registry.home()) else {
                return;
            };
            let loaded = Some(held);
            match super::deploy::send_conversation(
                &layout,
                loaded.as_ref(),
                session_id,
                platform,
                destination,
            ) {
                Ok(data) => writer.send(&ServerMessage::Reply { data }),
                Err(refusal) => writer.send(&ServerMessage::Error {
                    message: refusal.told(),
                }),
            }
        }
        ClientMessage::ForgetSession { session_id } => {
            let layout = crate::storage::Layout::at(registry.home());
            match super::sessionctl::forget(&layout, policy, registry, session_id) {
                Ok(data) => writer.send(&ServerMessage::Reply { data }),
                Err(refusal) => writer.send(&ServerMessage::Error {
                    message: refusal.told(),
                }),
            }
        }
        ClientMessage::Settings { keys } => {
            let Some(held) = configuration(writer, registry.home()) else {
                return;
            };
            let loaded = Some(held);
            let ordinary: Vec<String> = keys.iter()
                .filter(|key| !super::mail_config::accepts_mail_field(key)).cloned().collect();
            let mut rows = super::settings::values(loaded.as_ref(), &ordinary)
                .as_array().cloned().unwrap_or_default();
            if attachment.below_admin() {
                super::settings::withhold_what_only_admin_reads(&mut rows);
            }
            let mail: Vec<String> = keys.iter()
                .filter(|key| super::mail_config::accepts_mail_field(key)).cloned().collect();
            if !mail.is_empty() {
                match super::mail_config::mail_settings_rows(registry.home(), &mail) {
                    Ok(mail) => rows.extend(mail),
                    Err(refusal) => {
                        writer.send(&ServerMessage::Error { message: refusal.told() });
                        return;
                    }
                }
            }
            writer.send(&ServerMessage::Reply { data: serde_json::json!({"settings": rows}) });
        }
        ClientMessage::SettingSetList { key, values } => {
            let layout = crate::storage::Layout::at(registry.home());
            let written = a_settings_write(registry);
            match super::settings::set_list_from_the_page(&layout, key, values, &where_a_page_change_came_from(writer)) {
                Ok(data) => tell_the_writer_and_every_page(writer, registry, written, data, vec![key.clone()]),
                Err(refusal) => writer.send(&ServerMessage::Error { message: refusal.told() }),
            }
        }
        ClientMessage::SettingSet { key, value } => {
            let layout = crate::storage::Layout::at(registry.home());
            let written = a_settings_write(registry);
            let result = super::settings::set_from_the_page(&layout, key, value, &where_a_page_change_came_from(writer));
            match result {
                Ok(mut data) => {
                    if key == "mcp_server.slots" {
                        data["said"] = serde_json::json!(mcp.the_places_count_is_saved());
                    }
                    tell_the_writer_and_every_page(writer, registry, written, data, vec![key.clone()]);
                }
                Err(refusal) => writer.send(&ServerMessage::Error {
                    message: refusal.told(),
                }),
            }
        }
        ClientMessage::Models => {
            let layout = crate::storage::Layout::at(registry.home());
            let Some(held) = configuration(writer, registry.home()) else {
                return;
            };
            let loaded = Some(held);
            writer.send(&ServerMessage::Reply {
                data: super::models::installed(&layout, loaded.as_ref()),
            });
        }
        ClientMessage::ModelCatalog { provider } => {
            let Some(held) = configuration(writer, registry.home()) else {
                return;
            };
            match super::models::catalog_to_add_from(Some(&held), provider) {
                Ok(data) => writer.send(&ServerMessage::Reply { data }),
                Err(refusal) => writer.send(&ServerMessage::Error { message: refusal.told() }),
            }
        }
        ClientMessage::ModelAdd(asked) => {
            let layout = crate::storage::Layout::at(registry.home());
            let Some(held) = configuration(writer, registry.home()) else {
                return;
            };
            let mut admit = || {
                if let Some(why) = writer.admission_refusal(registry.home()) { return Err(why); }
                if let Some(level) = writer.remote_level(registry.home()).filter(|level| *level < super::levels::Level::Admin) {
                    return Err(if writer.device().is_some() {
                        super::levels::refused_for(level, super::levels::Level::Admin, "adding a model")
                    } else {
                        super::levels::refused_away_for(super::levels::Level::Admin, "adding a model")
                    });
                }
                Ok(())
            };
            match super::models::add_from_a_page_checked(&layout, Some(&held), asked, &mut admit) {
                Ok(data) => writer.send(&ServerMessage::Reply { data }),
                Err(refusal) => writer.send(&ServerMessage::Error { message: refusal.told() }),
            }
        }
        ClientMessage::ModelSet { session_id, model } => {
            let layout = crate::storage::Layout::at(registry.home());
            match super::models::switch_model_from(registry, &layout, session_id, model, attachment.held_for(session_id)) {
                Ok(data) => writer.send(&ServerMessage::Reply { data }),
                Err(refusal) => writer.send(&ServerMessage::Error { message: refusal.told() }),
            }
        }
        ClientMessage::Agents => {
            let layout = crate::storage::Layout::at(registry.home());
            let listed = crate::agents::identity::listing(&layout);
            let offered = crate::agents::builtin::known(&layout);
            let (platform_rows, index_unread) = match crate::agents::index::load(&layout) {
                Ok(reading) => (reading.records, reading.unread),
                Err(why) => (Vec::new(), vec![format!("could not be read: {why}")]),
            };
            let index_unread: Vec<String> = index_unread.into_iter().map(|why| format!("{}: {why}", crate::agents::index::path(&layout).display())).collect();
            let held = crate::config::load_for_the_daemon(registry.home()).ok();
            let unanswered = super::platforms::tokens_nobody_answers(&layout, held.as_ref());
            let own_name = super::platforms::the_own_agents_name(held.as_ref());
            let answered_by: serde_json::Map<String, serde_json::Value> = ["telegram", "discord", "slack"]
                .into_iter()
                .map(|platform| (platform.to_string(), serde_json::Value::from(super::platforms::who_answers_chat(held.as_ref(), &layout, platform))))
                .collect();
            writer.send(&ServerMessage::Reply {
                data: serde_json::json!({
                    "unanswered": unanswered,
                    "multi_agent": !super::platforms::the_own_agent_answers(held.as_ref()),
                    "own_agent": the_own_agent_for_the_page(&layout, held.as_ref(), &own_name),
                    "answered_by": answered_by,
                    "agents": offered
                        .iter()
                        .map(|agent| serde_json::json!({
                            "name": agent.name,
                            "role": agent.role,
                            "summary": agent.summary,
                            "installed": listed.agents.iter().any(|held| held.name == agent.name),
                            "shared_memory": crate::agents::access::reads_the_shared_shelf(&layout, Some(&agent.name)),
                        }))
                        .collect::<Vec<_>>(),
                    "unreadable": listed
                        .unread
                        .iter()
                        .map(|unread| format!("{} ({})", unread.name, unread.why))
                        .chain(index_unread.iter().cloned())
                        .collect::<Vec<_>>(),
                    "whole": listed.whole && index_unread.is_empty(),
                    "platforms": platform_rows
                        .iter()
                        .filter(|record| record.agent != super::platforms::THE_OWN_AGENT || super::platforms::the_own_agent_answers(held.as_ref()))
                        .flat_map(|record| {
                            let own = record.agent == super::platforms::THE_OWN_AGENT;
                            record.platforms.iter().map(|(platform, health)| serde_json::json!({
                                "agent": if own { own_name.as_str() } else { record.agent.as_str() },
                                "own_agent": own,
                                "platform": platform,
                                "health": health,
                            })).collect::<Vec<_>>()
                        })
                        .collect::<Vec<_>>(),
                }),
            });
        }
        ClientMessage::ChatAnswering { on } => {
            let layout = crate::storage::Layout::at(registry.home());
            match super::platforms::answer_chat(&layout, *on) {
                Ok(data) => writer.send(&ServerMessage::Reply { data }),
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::AgentSharedMemory { agent, reads } => {
            let layout = crate::storage::Layout::at(registry.home());
            if agent == crate::agents::team::OPERATOR || crate::agents::builtin::agent(&layout, agent).is_none() {
                writer.send(&ServerMessage::Error {
                    message: format!(
                        "There is no installed agent named `{agent}`, so its shared memory setting was not changed. \
                         `resolute agent list` names the installed agents; the setting can be turned on once one is installed."
                    ),
                });
                return;
            }
            let changed = crate::agents::index::amend_access(
                &layout,
                agent,
                |overlay| {
                    overlay.shared_memory = Some(*reads);
                    Ok(())
                },
                policy,
            );
            match changed {
                Ok(_) => writer.send(&ServerMessage::Reply {
                    data: serde_json::json!({
                        "agent": agent,
                        "shared_memory": crate::agents::access::reads_the_shared_shelf(&layout, Some(agent.as_str())),
                    }),
                }),
                Err(why) => writer.send(&ServerMessage::Error {
                    message: if *reads {
                        format!(
                            "The shared memory setting for `{agent}` was not changed: {why} \
                             The operator can turn it on with `resolute agent access grant {agent} --shared-memory`."
                        )
                    } else {
                        format!(
                            "The shared memory setting for `{agent}` was not changed: {why} \
                             The operator can turn it off with `resolute agent access revoke {agent} --shared-memory`."
                        )
                    },
                }),
            }
        }
        ClientMessage::PinSession { session_id, pinned } => {
            let layout = crate::storage::Layout::at(registry.home());
            match super::sessionctl::pin(&layout, policy, registry, session_id, *pinned) {
                Ok(data) => writer.send(&ServerMessage::Reply { data }),
                Err(refusal) => writer.send(&ServerMessage::Error {
                    message: refusal.told(),
                }),
            }
        }
        ClientMessage::RenameSession { session_id, label } => {
            let layout = crate::storage::Layout::at(registry.home());
            match super::sessionctl::rename(&layout, policy, registry, session_id, label) {
                Ok(data) => writer.send(&ServerMessage::Reply { data }),
                Err(refusal) => writer.send(&ServerMessage::Error {
                    message: refusal.told(),
                }),
            }
        }
        ClientMessage::AttachFile {
            session_id,
            name,
            bytes,
        } => {
            if let Err(message) = the_pages_control(registry, attachment, session_id) {
                return writer.send(&ServerMessage::Error { message });
            }
            let layout = crate::storage::Layout::at(registry.home());
            match super::sessionctl::keep_a_file(&layout, policy, registry, session_id, name, bytes)
            {
                Ok(data) => writer.send(&ServerMessage::Reply { data }),
                Err(refusal) => writer.send(&ServerMessage::Error {
                    message: refusal.told(),
                }),
            }
        }
        ClientMessage::PlatformPair { platform, add_another } => {
            match super::platform_pairing::begin_options(registry.home(), platform, *add_another) {
                Ok(mut data) => {
                    super::restart::after_save(registry, &mut data);
                    writer.send(&ServerMessage::Reply { data });
                }
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::PlatformPairStatus { platform } => {
            match super::platform_pairing::status(registry.home(), platform) {
                Ok(data) => writer.send(&ServerMessage::Reply { data }),
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::PlatformUnpair { platform, conversation, reset } => {
            match super::platform_pairing::unpair(registry.home(), platform, conversation.as_deref(), *reset) {
                Ok(mut data) => {
                    super::restart::after_save(registry, &mut data);
                    writer.send(&ServerMessage::Reply { data });
                }
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::SecretSet { key, value } => {
            let layout = crate::storage::Layout::at(registry.home());
            let Some(held) = configuration(writer, registry.home()) else {
                return;
            };
            let loaded = Some(held);
            let secrets = super::models::credential_destination(&layout, loaded.as_ref());
            let written = a_settings_write(registry);
            let result = if super::mail_config::accepts_mail_field(key) {
                super::mail_config::keep_mail_field(layout.root(), &secrets, key, value, true)
            } else {
                super::settings::write_secret(&layout.config(), &secrets, key, value)
            };
            match result {
                Ok(data) => {
                    let unkept = crate::security::trust_log::note_a_setting(&layout, key, &format!("was set {}", where_a_page_change_came_from(writer)));
                    crate::security::trust_log::tell_whoever_acted_if_unkept(unkept);
                    crate::sandbox::redaction::daemon_reads_its_secrets_again(registry.home());
                    tell_the_writer_and_every_page(writer, registry, written, data, vec![key.clone()]);
                }
                Err(refusal) => writer.send(&ServerMessage::Error {
                    message: refusal.told(),
                }),
            }
        }
        ClientMessage::McpNetwork { action, value } => {
            match mcp.network_control(action, value) {
                Ok(data) => writer.send(&ServerMessage::Reply { data }),
                Err(message) => writer.send(&ServerMessage::Error { message }),
            }
        }
        ClientMessage::Mcp { action } => {
            use super::protocol::McpAction;
            match action {
                McpAction::Start => match mcp.start() {
                    Ok(notes) => writer.send(&ServerMessage::Reply {
                        data: serde_json::json!({"started": true, "notes": notes}),
                    }),
                    Err(message) => writer.send(&ServerMessage::Error { message }),
                },
                McpAction::Stop => match mcp.stop() {
                    Ok(()) => writer.send(&ServerMessage::Reply {
                        data: serde_json::json!({"stopped": true, "starts_with_the_daemon": crate::mcp::listen::starts_with_the_daemon(registry.home())}),
                    }),
                    Err(message) => writer.send(&ServerMessage::Error { message }),
                },
                McpAction::Status => writer.send(&ServerMessage::Reply { data: mcp.status() }),
                McpAction::Clients => writer.send(&ServerMessage::Reply {
                    data: serde_json::json!({"clients": mcp.clients()}),
                }),
                McpAction::ReloadTokens => writer.send(&ServerMessage::Reply {
                    data: serde_json::json!({"disconnected": mcp.reload_tokens()}),
                }),
            }
        }
    }
}

pub fn reads_a_session_that_has_ended(registry: &Registry, message: &ClientMessage) -> bool {
    let (ClientMessage::ChronicleSteps { session_id, .. }
    | ClientMessage::ChronicleEvent { session_id, .. }
    | ClientMessage::SessionEvents { session_id, .. }
    | ClientMessage::SessionGrants { session_id }
    | ClientMessage::Status { session_id }) = message
    else {
        return false;
    };
    if registry.require_live(session_id).is_ok() {
        return false;
    }
    let layout = crate::storage::Layout::at(registry.home());
    match crate::cli::sessions_cmd::scan_one(&layout, session_id.clone()) {
        crate::cli::sessions_cmd::Scanned::Row(row) => row.state.is_terminal(),
        _ => crate::session::Meta::read(&layout, session_id).is_some_and(|meta| meta.state.is_terminal()),
    }
}


fn the_own_agent_for_the_page(layout: &crate::storage::Layout, held: Option<&crate::config::Config>, name: &str) -> serde_json::Value {
    let limits = super::platforms::the_chat_limits(held);
    let chats = crate::agents::connector::PlatformPolicy::from_config(held);
    let now = crate::events::clock::now_iso8601();
    let spend = crate::agents::index::row_of(layout, super::platforms::THE_OWN_AGENT).ok().map(|record| (record.spend.today(&now), record.spend.this_month(&now), record.spend.unreported_today(&now), record.spend.unreported_this_month(&now)));
    serde_json::json!({
        "name": name,
        "chat_limits_unreadable": held.is_none().then_some(super::platforms::CHAT_CAP_UNREADABLE),
        "group_chats_read_memory": chats.group_chats_read_memory,
        "owner_chat_approvals": chats.owner_chat_approvals,
        "owner_chat_approvals_effective": chats.the_owners_chat_approves(),
        "owner_chat_approvals_held_on": chats.allow_permission_prompts.then_some(crate::agents::connector::OWNER_CHAT_APPROVALS_HELD_ON),
        "answers_chat": super::platforms::the_own_agent_answers_chat(layout),
        "chat_daily_cost_limit": limits.daily_cost_limit,
        "chat_monthly_cost_limit": limits.monthly_cost_limit,
        "chat_spent_today": spend.map(|held| held.0),
        "chat_spent_this_month": spend.map(|held| held.1),
        "chat_unpriced_turns_today": spend.map(|held| held.2),
        "chat_unpriced_turns_this_month": spend.map(|held| held.3),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn inline_display_does_not_allocate_another_copy_of_content() {
        let payload = serde_json::json!({"content":"inline-content".repeat(8192), "storage":"inline"});
        let event = crate::events::Event::new(1, "t", "s_inline", "model_turn", payload.as_object().unwrap().clone());
        let value: serde_json::Value = serde_json::from_str(&event.to_json()).unwrap();
        let before = crate::events::log::allocated_bytes_for_test();
        let shown = super::whole_again(std::path::Path::new("unused-inline-cache"), value);
        let allocated = crate::events::log::allocated_bytes_for_test() - before;
        let content = shown["payload"]["content"].as_str().unwrap();
        assert_eq!(content.len(), 114688);
        eprintln!("measured inline display: content_bytes={}, allocated_bytes={allocated}", content.len());
        assert!(allocated < content.len(), "inline display allocated {allocated} bytes to show content that needed no blob restoration");
    }

    #[test]
    fn a_warm_inline_page_allocates_only_its_returned_content_copy() {
        let Some(fixture) = crate::events::log::argument_display_fixture::create() else { return; };
        let payload = serde_json::json!({"content":"inline-content".repeat(8192), "storage":"inline"});
        let event = crate::events::Event::new(1, "t", &fixture.session, "user_msg", payload.as_object().unwrap().clone());
        let path = fixture.layout.session_events(&fixture.session);
        std::fs::write(&path, format!("{}\n", event.to_json())).unwrap();
        let first = super::events_for_a_page(&path, 0).unwrap();
        let before = crate::events::log::allocated_bytes_for_test();
        let warm = super::events_for_a_page(&path, 0).unwrap();
        let allocated = crate::events::log::allocated_bytes_for_test() - before;
        let content = warm["events"][0]["payload"]["content"].as_str().unwrap();
        assert_eq!(first, warm);
        eprintln!("measured warm inline page: content_bytes={}, allocated_bytes={allocated}", content.len());
        assert!(allocated < content.len() * 2, "warm display copied already parsed content more than once: {allocated}");
    }

    #[test]
    fn socket_display_restores_provider_and_spilled_content() {
        let Some(fixture) = crate::events::log::argument_display_fixture::create() else { return; };
        let cache = fixture.layout.session_cache(&fixture.session);
        for provider in [false, true] {
            let content = if provider { fixture.args.clone() } else { serde_json::json!("display-body".repeat(1024)) };
            let bytes = if provider { serde_json::to_vec(&content).unwrap() } else { content.as_str().unwrap().as_bytes().to_vec() };
            let hash = crate::events::log::sha256_hex(&bytes);
            std::fs::write(cache.join(&hash), bytes).unwrap();
            let payload = if provider {
                serde_json::json!({"provider_content":{}, "provider_content_blob_hash":hash, "storage":"inline"})
            } else {
                serde_json::json!({"content":"", "blob_hash":hash, "storage":"spilled"})
            };
            let event = crate::events::Event::new(1, "t", &fixture.session, if provider { "model_turn" } else { "user_msg" }, payload.as_object().unwrap().clone());
            let value = serde_json::from_str(&event.to_json()).unwrap();
            let shown = super::whole_again(&cache, value);
            assert_eq!(shown["payload"][if provider { "provider_content" } else { "content" }], content);
        }
        eprintln!("measured socket display: provider-content reference and spilled text restored");
    }

    #[test]
    fn a_cached_tail_rechecks_argument_blobs_after_display() {
        let Some(fixture) = crate::events::log::argument_display_fixture::create() else { return; };
        let path = fixture.layout.session_events(&fixture.session);
        let first = super::events_for_a_page(&path, 0).unwrap();
        assert_eq!(first["events"][1]["payload"]["args"], fixture.args);
        crate::events::log::argument_display_fixture::change(&fixture, 1);
        let missing = super::events_for_a_page(&path, 0).unwrap();
        assert!(crate::events::log::argument_display_fixture::repair_note(&missing["events"][1]["payload"]["args"]));
        std::fs::write(&fixture.blob, serde_json::to_vec(&fixture.args).unwrap()).unwrap();
        let repaired = super::events_for_a_page(&path, 0).unwrap();
        assert_eq!(repaired["events"][1]["payload"]["args"], fixture.args);
        crate::events::log::argument_display_fixture::change(&fixture, 2);
        let corrupt = super::events_for_a_page(&path, 0).unwrap();
        assert!(crate::events::log::argument_display_fixture::repair_note(&corrupt["events"][1]["payload"]["args"]));
        eprintln!("measured cached tail blob changes: intact, missing, restored, corrupt");
    }

    #[test]
    fn socket_tail_restores_spilled_arguments_and_names_repairs() {
        let measured = std::time::Instant::now();
        let mut checked = 0;
        let mut failures = Vec::new();
        for damage in 0..3 {
            let Some(fixture) = crate::events::log::argument_display_fixture::create() else { return; };
            crate::events::log::argument_display_fixture::change(&fixture, damage);
            let page = super::events_for_a_page(&fixture.layout.session_events(&fixture.session), 0).unwrap();
            let events = page["events"].as_array().expect("the socket page must retain its event window");
            assert_eq!(events.len(), 2, "argument damage blanked the socket event window");
            let nested = &events[0]["payload"]["tool_calls"];
            let top = &events[1]["payload"]["args"];
            let visible = if damage == 0 { *top == fixture.args && nested[1]["args"] == fixture.args && nested[0]["args"]["path"] == "ordinary.txt" } else { crate::events::log::argument_display_fixture::repair_note(top) && crate::events::log::argument_display_fixture::repair_note(&nested[0]["args"]) && crate::events::log::argument_display_fixture::repair_note(&nested[1]["args"]) };
            if !visible { failures.push(damage); }
            checked += 1;
        }
        eprintln!("measured socket argument display: cases={checked}, intact=1, missing=1, corrupt=1, failures={}, elapsed={:?}", failures.len(), measured.elapsed());
        assert_eq!(checked, 3);
        assert!(failures.is_empty(), "socket argument display lost originals or readable repair notes: {failures:?}");
    }

    #[test]
    fn a_terminal_whose_client_runs_under_ssh_is_said_to_be_over_ssh() {
        let told = |entries: &[&str]| super::its_environment_says_ssh(entries.join("\0").as_bytes());
        assert!(told(&["HOME=/home/op", "SSH_CONNECTION=192.168.1.5 50122 192.168.1.20 22", "TERM=xterm"]), "a client started over ssh was not seen as one");
        assert!(told(&["SSH_TTY=/dev/pts/3"]), "a client with an ssh terminal was not seen as over ssh");
        assert!(!told(&["HOME=/home/op", "TERM=xterm"]) && !told(&["SSH_CONNECTION="]) && !told(&["NOT_SSH_TTY=/dev/pts/3"]), "a client on this machine was said to be over ssh");
    }

    #[test]
    fn a_program_reached_over_ssh_is_not_called_a_terminal() {
        use super::Sink;
        let (ours, _theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        let mut writer = super::Writer::new(ours);
        writer.over_ssh = false;
        assert_eq!(writer.reached_from(), None, "the control failed: a client on this machine was said to be reached over ssh");
        writer.over_ssh = true;
        assert_eq!(writer.reached_from().as_deref(), Some("a program over ssh from another machine"), "a program on the control socket that asked for no terminal, such as a --json client, is called a terminal over ssh");
        writer.terminal.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(writer.reached_from().as_deref(), Some("a terminal over ssh from another machine"), "the control failed: a terminal reached over ssh is no longer called one");
    }

    #[test]
    fn a_client_in_a_multiplexer_started_over_ssh_is_not_said_to_be_on_another_machine() {
        use super::Sink;
        let told = |entries: &[&str]| super::its_environment_says_a_multiplexer(entries.join("\0").as_bytes());
        assert!(told(&["SSH_CONNECTION=192.168.1.5 50122 192.168.1.20 22", "TMUX=/tmp/tmux-1000/default,4242,0"]) && told(&["STY=4242.pts-3.box"]), "a client inside tmux or screen was not seen as one");
        assert!(!told(&["SSH_CONNECTION=192.168.1.5 50122 192.168.1.20 22", "TERM=xterm"]) && !told(&["TMUX="]) && !told(&["NOT_TMUX=/tmp/x"]), "the control failed: a client outside tmux and screen was seen inside one");
        let (ours, _theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        let mut writer = super::Writer::new(ours);
        writer.over_ssh = true;
        writer.in_a_multiplexer = true;
        let program = writer.reached_from().unwrap_or_default();
        writer.terminal.store(true, std::sync::atomic::Ordering::SeqCst);
        let terminal = writer.reached_from().unwrap_or_default();
        writer.in_a_multiplexer = false;
        assert_eq!(writer.reached_from().as_deref(), Some("a terminal over ssh from another machine"), "the control failed: a terminal over ssh outside tmux is no longer called one");
        for said in [&program, &terminal] {
            assert!(said.contains("tmux or screen") && said.contains("this machine or another") && !said.ends_with("from another machine"), "a client in a tmux or screen session started over ssh, which may be attached here, was said to be on another machine: {said}");
        }
        let line = crate::context::surfaces_line(&[format!("{terminal} (in control)")]).unwrap_or_default();
        assert!(line.contains("show what they need in the chat"), "a terminal that may be on another machine was not told to show things in the chat, as main did for every ssh client: {line}");
    }

    #[test]
    fn a_page_that_sends_a_field_this_build_does_not_read_is_still_a_page_and_still_held_off() {
        struct Page;
        impl super::Sink for Page {
            fn send(&self, _: &super::ServerMessage) {}
            fn device(&self) -> Option<String> { None }
            fn asks_a_person(&self) -> bool { true }
            fn is_a_page(&self) -> bool { true }
            fn reached_from(&self) -> Option<String> { Some("the dashboard in a web browser away from home, opened at the address the operator chose".into()) }
            fn admission_refusal(&self, _: &std::path::Path) -> Option<String> { Some("held off by a lockdown".into()) }
        }
        let page: std::sync::Arc<dyn super::Sink> = std::sync::Arc::new(Page);
        let wrapped = super::naming_what_it_ignored(&page, r#"{"type":"status","session_id":"s","not_a_field":1}"#);
        assert!(!std::sync::Arc::ptr_eq(&wrapped, &page), "the control failed: the unread field did not wrap the sink");
        assert!(wrapped.is_a_page(), "a page that sent an unread field is no longer a page");
        assert_eq!(wrapped.reached_from(), page.reached_from(), "where the page is was lost by the wrapper");
        assert_eq!(wrapped.admission_refusal(std::path::Path::new("/")), page.admission_refusal(std::path::Path::new("/")), "a lockdown stopped holding off a page that sent an unread field");
    }


    #[test]
    fn a_wake_that_takes_a_while_is_said_to_be_running_while_it_runs() {
        use super::super::registry::Sink;
        struct Heard(std::sync::Mutex<usize>);
        impl Sink for Heard {
            fn send(&self, message: &super::ServerMessage) { if let super::ServerMessage::Notice { .. } = message { *self.0.lock().unwrap() += 1; } }
            fn device(&self) -> Option<String> { None }
            fn asks_a_person(&self) -> bool { false }
        }
        let heard = std::sync::Arc::new(Heard(std::sync::Mutex::new(0)));
        let writer: std::sync::Arc<dyn Sink> = heard.clone();
        let quick = super::while_it_runs_say_so(&writer, std::time::Duration::from_millis(300), || 8);
        let after_quick = *heard.0.lock().unwrap();
        let slow = super::while_it_runs_say_so(&writer, std::time::Duration::from_millis(300), || { std::thread::sleep(std::time::Duration::from_millis(1100)); 7 });
        let after_slow = *heard.0.lock().unwrap();
        assert_eq!((quick, slow), (8, 7));
        assert_eq!(after_quick, 0, "the control failed: work that finished at once was said to be running");
        assert!(after_slow >= 2, "a wake that ran for a while sent its caller nothing, so the caller cannot tell it from a wedged daemon: {after_slow} notices");
    }

    #[test]
    fn the_terminal_queue_byte_limit_also_counts_its_first_frame() {
        use super::super::registry::Sink;
        let (stream, peer) = std::os::unix::net::UnixStream::pair().unwrap();
        let writer = super::Writer::new(stream);
        let message = super::ServerMessage::Output { session_id: "held".into(), bytes: vec![b'x'; super::TERMINAL_QUEUE_BYTES + 1] };
        writer.send(&message);
        assert!(writer.messages.overbound.load(std::sync::atomic::Ordering::SeqCst), "the empty queue admitted a frame larger than its entire byte allowance");
        let _ = peer.shutdown(std::net::Shutdown::Both);
        let (stream, peer) = std::os::unix::net::UnixStream::pair().unwrap();
        let writer = super::Writer::new(stream);
        let answer = super::ServerMessage::Reply { data: serde_json::json!({"events": "x".repeat(super::TERMINAL_QUEUE_BYTES + 1)}) };
        writer.send(&answer);
        assert!(!writer.messages.overbound.load(std::sync::atomic::Ordering::SeqCst), "an answer the client asked for, larger than the streamed-output allowance, cut the client off");
        let _ = peer.shutdown(std::net::Shutdown::Both);
    }
    use super::*;
    use std::io::Read;
    use std::time::{Duration, Instant};

    #[test]
    fn a_decision_names_where_the_page_is_now_not_where_it_said_hello() {
        let mut page = Attachment::for_a_page_at("page at http://127.0.0.1:1776 from 127.0.0.1:40001".to_string());
        assert!(page.decided_by().contains("40001"), "the control failed: {}", page.decided_by());
        page.moved_to("page at http://127.0.0.1:1776 from 127.0.0.1:40002".to_string());
        assert!(
            page.decided_by().contains("40002") && !page.decided_by().contains("40001"),
            "a decision still names the address the page said hello from: {}",
            page.decided_by()
        );
    }

    #[test]
    fn every_store_action_is_a_read_or_a_write_and_never_both() {
        for store in crate::storage::stores::ALL.iter() {
            for action in crate::daemon::stores::actions(*store) {
                let read = STORE_READS.contains(action);
                let write = STORE_WRITES.contains(action);
                assert!(
                    read != write,
                    "`{action}` on the {} store is {}, so a page either re-reads after a read \
                     and asks again forever, or is never told a write happened",
                    store.key(),
                    if read { "listed as both a read and a write" } else { "listed as neither" }
                );
            }
        }
    }

    struct Wire {
        client: UnixStream,
        held: Vec<u8>,
        dir: std::path::PathBuf,
    }

    pub(crate) fn test_control(
        registry: &Registry,
        home: &std::path::Path,
    ) -> Arc<crate::mcp::listen::Control> {
        Arc::new(crate::mcp::listen::Control::new(
            registry.clone(),
            crate::storage::Layout::at(home),
            crate::mcp::provider::Settings::default(),
            crate::storage::perms::Policy::default(),
        ))
    }

    #[test]
    fn does_the_wire_configuration_refusal_name_the_host_repair() {
        let (mut wire, _registry) = wire("configuration-repair");
        wire.send(&ClientMessage::Providers);
        wire.wait_for(|message| matches!(message, ServerMessage::Reply { .. }));
        std::fs::write(wire.dir.join("home/config.toml"), "[unclosed").unwrap();
        wire.send(&ClientMessage::Providers);
        let answer = wire.wait_for(|message| matches!(message, ServerMessage::Error { .. }));
        let ServerMessage::Error { message } = answer else { unreachable!() };
        assert!(message.contains("operator") && message.contains("resolute config check") && message.contains("daemon host"), "{message}");
    }

    fn wire(tag: &str) -> (Wire, Registry) {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-conn-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).unwrap();
        std::fs::create_dir_all(dir.join("proj")).unwrap();
        std::fs::write(dir.join("home/config.toml"), "[model]\nid = \"test/model\"\n").unwrap();

        let registry = Registry::new(dir.join("home"), super::super::perm::Broker::new());
        let (client, server) = UnixStream::pair().unwrap();
        let served = registry.clone();
        let mcp = test_control(&registry, &dir.join("home"));
        std::thread::spawn(move || serve(server, served, mcp));
        (
            Wire {
                client,
                held: Vec::new(),
                dir,
            },
            registry,
        )
    }

    impl Drop for Wire {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Wire {
        fn send(&mut self, message: &ClientMessage) {
            let line = encode(&message.to_json());
            self.client.write_all(line.as_bytes()).unwrap();
            self.client.flush().unwrap();
        }

        fn send_raw(&mut self, line: &str) {
            self.client.write_all(line.as_bytes()).unwrap();
            self.client.write_all(b"\n").unwrap();
            self.client.flush().unwrap();
        }

        fn take_a_line(&mut self) -> Option<String> {
            let at = self.held.iter().position(|byte| *byte == b'\n')?;
            let line = self.held.drain(..=at).collect::<Vec<u8>>();
            Some(String::from_utf8_lossy(&line).to_string())
        }

        fn wait_for<F: Fn(&ServerMessage) -> bool>(&mut self, predicate: F) -> ServerMessage {
            self.client
                .set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            let started = Instant::now();
            let deadline = started + Duration::from_secs(15);
            let mut seen: Vec<String> = Vec::new();
            let mut unparsed = 0usize;
            let mut closed = false;
            let mut chunk = [0u8; 8192];
            while Instant::now() < deadline {
                while let Some(line) = self.take_a_line() {
                    match ServerMessage::parse(&line) {
                        Ok(message) => {
                            if predicate(&message) {
                                return message;
                            }
                            seen.push(format!("{message:?}"));
                        }
                        Err(_) => unparsed += 1,
                    }
                }
                match self.client.read(&mut chunk) {
                    Ok(0) => {
                        closed = true;
                        break;
                    }
                    Ok(read) => self.held.extend_from_slice(&chunk[..read]),
                    Err(err)
                        if matches!(
                            err.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) =>
                    {
                        continue
                    }
                    Err(_) => {
                        closed = true;
                        break;
                    }
                }
            }
            while let Some(line) = self.take_a_line() {
                match ServerMessage::parse(&line) {
                    Ok(message) => {
                        if predicate(&message) {
                            return message;
                        }
                        seen.push(format!("{message:?}"));
                    }
                    Err(_) => unparsed += 1,
                }
            }
            panic!(
                "timed out after {:?} waiting for a frame. \
                 The connection {}. {} frame(s) arrived and none matched, \
                 plus {unparsed} unparsable line(s):\n{}",
                started.elapsed(),
                if closed { "CLOSED" } else { "stayed open" },
                seen.len(),
                seen.join("\n")
            );
        }
    }

    #[test]
    fn saving_a_silent_provider_replies_without_waiting_and_releases_the_settings_lock() {
        let (mut wire, registry) = wire("provider-save-unblocked");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/v1", listener.local_addr().unwrap());
        let before = Instant::now();
        wire.send(&ClientMessage::ProviderSave { provider: "ollama".into(), base_url: address, api_key: String::new(), create: false });
        let answer = wire.wait_for(|message| matches!(message, ServerMessage::Reply { .. } | ServerMessage::Error { .. }));
        assert!(matches!(answer, ServerMessage::Reply { .. }), "{answer:?}");
        assert!(before.elapsed() < Duration::from_secs(2), "provider save waited for its catalog: {:?}", before.elapsed());
        let (tx, rx) = std::sync::mpsc::channel();
        let registry = registry.clone();
        let check = std::thread::spawn(move || {
            let _held = registry.while_settings_are_written();
            tx.send(()).unwrap();
        });
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_ok(), "the settings write lock remained held after the reply");
        check.join().unwrap();
        listener.set_nonblocking(true).unwrap();
        assert!(listener.accept().is_err(), "saving the connection fetched the catalog");
    }

    struct Watched {
        wire: Wire,
        home: std::path::PathBuf,
        page: Arc<super::super::browser::Outbox>,
        _watch: super::super::store_watch::Watch,
    }

    impl Watched {
        fn new(tag: &str) -> Watched {
            let (wire, registry) = wire(tag);
            let home = registry.home().to_path_buf();
            let layout = crate::storage::Layout::at(&home);
            let page = Arc::new(super::super::browser::Outbox::default());
            registry.watch_page_list(&page);
            let log = Arc::new(super::super::log::DaemonLog::open(&layout.daemon_log(), false).unwrap());
            let watch = super::super::store_watch::watch_the_stores(crate::storage::stores::Roots::under_home(&layout), registry.clone(), log).unwrap();
            let started_by = Instant::now() + super::super::store_watch::TICK * 2;
            while !std::fs::read_to_string(layout.daemon_log()).unwrap_or_default().contains("store watch started") && Instant::now() < started_by {
                std::thread::sleep(Duration::from_millis(20));
            }
            Watched { wire, home, page, _watch: watch }
        }

        fn announced(&self, within: Duration) -> Vec<serde_json::Value> {
            let until = Instant::now() + within;
            let mut out = Vec::new();
            while Instant::now() < until {
                if let Some(line) = self.page.take_line(Duration::from_millis(50)) {
                    let parsed: serde_json::Value = serde_json::from_str(line.trim()).unwrap_or_default();
                    if parsed["type"] == "settings.changed" { out.push(parsed["revision"].clone()); }
                }
            }
            out
        }

        fn just_after_a_tick(&self) {
            std::fs::write(self.home.join("config.toml"), "[model]\nid = \"test/model\"\n[display]\nfollow_the_latest = true\n").unwrap();
            let until = Instant::now() + super::super::store_watch::TICK * 3;
            while Instant::now() < until {
                if let Some(line) = self.page.take_line(Duration::from_millis(10))
                    && line.contains("settings.changed")
                {
                    return;
                }
            }
            panic!("the control failed: the store watch never announced an edit, so no tick could be found");
        }

        fn answer(&mut self, message: ClientMessage) -> serde_json::Value {
            self.wire.send(&message);
            let answered = self.wire.wait_for(|message| matches!(message, ServerMessage::Reply { .. } | ServerMessage::Error { .. }));
            let ServerMessage::Reply { data } = answered else { panic!("the control failed: the write was refused: {answered:?}") };
            data
        }
    }

    #[test]
    fn a_change_made_elsewhere_just_before_a_page_write_is_not_announced_as_that_pages_own() {
        for tag in ["setting", "secret"] {
            let write = || match tag {
                "setting" => ClientMessage::SettingSet { key: "display.follow_the_latest".into(), value: "false".into() },
                _ => ClientMessage::SecretSet { key: "model.api_key".into(), value: "k-typed-on-the-page".into() },
            };
            let mut watched = Watched::new(&format!("elsewhere-{tag}"));
            watched.just_after_a_tick();
            std::fs::write(watched.home.join("config.toml"), "[model]\nid = \"test/model\"\n[display]\nfollow_the_latest = true\n[operator]\nname = \"changed elsewhere\"\n").unwrap();
            let data = watched.answer(write());
            let told = data["revision"].clone();
            let heard = watched.announced(super::super::store_watch::TICK * 3);
            assert!(!heard.is_empty(), "{tag}: the control failed: nothing was announced");
            assert!(
                heard.iter().any(|revision| told.is_null() || revision.is_null() || *revision != told),
                "{tag}: an edit made elsewhere just before the page wrote was announced only under the revision the page was told is its own, so the page never reads it: told {told}, heard {heard:?}"
            );
        }
        let mut quiet = Watched::new("elsewhere-control");
        quiet.just_after_a_tick();
        let told = quiet.answer(ClientMessage::SettingSet { key: "display.follow_the_latest".into(), value: "false".into() })["revision"].clone();
        let heard = quiet.announced(super::super::store_watch::TICK * 3);
        assert!(told.as_str().is_some_and(|told| !told.is_empty()), "the control failed: a write with nothing pending is not told its revision");
        assert!(!heard.is_empty() && heard.iter().all(|revision| *revision == told), "the control failed: a write with nothing pending was announced under another revision: told {told}, heard {heard:?}");
    }

    #[test]
    fn a_backup_configuration_waiting_on_its_checks_does_not_stop_the_store_watch() {
        let mut watched = Watched::new("backup-held");
        let password = "correct horse battery";
        crate::daemon::credentials::set_the_password(&watched.home, password).unwrap();
        let key = watched.home.join(crate::backup::BACKUP_MACHINE_KEY);
        let held = crate::storage::lock::exclusive(&key);
        assert!(held.was_taken(), "the control failed: the machine backup key could not be held");
        let waiting_before = crate::storage::lock::waiters_seen_on(&key);
        let folder = watched.wire.dir.join("copies");
        watched.wire.send(&ClientMessage::BackupConfigure { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 2, folder: folder.display().to_string(), max_size: 0, password: password.into() });
        let until = Instant::now() + Duration::from_secs(10);
        while crate::storage::lock::waiters_seen_on(&key) == waiting_before && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(crate::storage::lock::waiters_seen_on(&key) > waiting_before, "the control failed: the backup configuration never waited on the machine key");
        let _ = watched.announced(Duration::from_millis(100));
        std::fs::write(watched.home.join("config.toml"), "[model]\nid = \"test/model\"\n[operator]\nname = \"changed while a backup waits\"\n").unwrap();
        let heard = watched.announced(super::super::store_watch::TICK * 3);
        drop(held);
        let answered = watched.wire.wait_for(|message| matches!(message, ServerMessage::Reply { .. } | ServerMessage::Error { .. }));
        assert!(!heard.is_empty(), "a backup configuration waiting on its password check and the machine key stopped the store watch, so no page heard a change made meanwhile");
        assert!(matches!(answered, ServerMessage::Reply { .. }), "the control failed: the backup configuration did not finish once the key was free: {answered:?}");
    }

    #[test]
    fn a_settings_write_tells_its_writer_the_revision_every_page_and_the_store_watch_announce() {
        let (mut wire, registry) = wire("revision");
        let home = registry.home().to_path_buf();
        let layout = crate::storage::Layout::at(&home);
        let page = Arc::new(super::super::browser::Outbox::default());
        registry.watch_page_list(&page);
        let log = Arc::new(super::super::log::DaemonLog::open(&layout.daemon_log(), false).unwrap());
        let watch = super::super::store_watch::watch_the_stores(crate::storage::stores::Roots::under_home(&layout), registry.clone(), log).unwrap();
        let started_by = Instant::now() + super::super::store_watch::TICK * 2;
        while !std::fs::read_to_string(layout.daemon_log()).unwrap_or_default().contains("store watch started") && Instant::now() < started_by {
            std::thread::sleep(Duration::from_millis(20));
        }
        let announced = |within: Duration| -> Vec<serde_json::Value> {
            let until = Instant::now() + within;
            let mut out = Vec::new();
            while Instant::now() < until {
                if let Some(line) = page.take_line(Duration::from_millis(100)) {
                    let parsed: serde_json::Value = serde_json::from_str(line.trim()).unwrap_or_default();
                    if parsed["type"] == "settings.changed" { out.push(parsed["revision"].clone()); }
                }
            }
            out
        };
        wire.send(&ClientMessage::SettingSet { key: "display.follow_the_latest".into(), value: "false".into() });
        let answered = wire.wait_for(|message| matches!(message, ServerMessage::Reply { .. } | ServerMessage::Error { .. }));
        let ServerMessage::Reply { data } = answered else { panic!("the control failed: the setting was refused: {answered:?}") };
        let told = data["revision"].clone();
        let heard = announced(super::super::store_watch::TICK * 3);
        std::fs::write(home.join("config.toml"), "[model]\nid = \"test/model\"\n[display]\nfollow_the_latest = true\n").unwrap();
        let elsewhere = announced(super::super::store_watch::TICK * 3);
        drop(watch);
        assert!(told.as_str().is_some_and(|told| !told.is_empty()), "the writer is not told which revision of the configuration its write made, so a page cannot tell its own write's announcement from a change made elsewhere: {data}");
        assert!(heard.len() >= 2, "the control failed: the page did not hear both the write's announcement and the store watch's: {heard:?}");
        assert!(heard.iter().all(|revision| *revision == told), "a page heard the write announced as a revision other than the one its writer was told, so the writer reads its own write as a change from elsewhere: told {told}, heard {heard:?}");
        assert!(!elsewhere.is_empty(), "the control failed: an edit of the file by hand was not announced");
        assert!(elsewhere.iter().all(|revision| revision.as_str().is_some_and(|one| !one.is_empty()) && *revision != told), "an edit made elsewhere is announced as the revision a page wrote, so that page would never read it: told {told}, heard {elsewhere:?}");
    }

    #[test]
    fn an_event_line_with_no_sequence_number_is_counted_as_unreadable_and_not_dropped() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-conn-noseq-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("events.jsonl");
        std::fs::write(
            &log,
            "{\"seq\":0,\"type\":\"session_start\"}\n{\"type\":\"model_turn\"}\n{\"seq\":2,\"type\":\"user_msg\"}\n",
        )
        .unwrap();
        let from_the_start = events_for_a_page(&log, 0).unwrap();
        let from_later = events_for_a_page(&log, 1).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(from_the_start["events"].as_array().map(Vec::len), Some(2), "{from_the_start}");
        assert_eq!(from_the_start["unreadable"], 1, "an event with no sequence number was passed over: {from_the_start}");
        assert_eq!(from_later["events"].as_array().map(Vec::len), Some(1), "the control: from seq 1 only seq 2 is kept: {from_later}");
        assert_eq!(from_later["unreadable"], 1, "asked from a later event, a line with no sequence number vanished: {from_later}");
    }

    #[test]
    fn a_tail_kept_between_reads_answers_as_a_fresh_read_after_appends_rewrites_and_a_torn_line() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-conn-tail-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("events.jsonl");
        let line = |seq: usize| format!("{{\"seq\":{seq},\"type\":\"user_msg\"}}\n");
        let fresh = |name: &str| {
            let copy = dir.join(name);
            std::fs::copy(&log, &copy).unwrap();
            events_for_a_page(&copy, 0).unwrap()
        };
        std::fs::write(&log, (0..EVENTS_REPLAYED + 5).map(line).collect::<String>()).unwrap();
        let first = events_for_a_page(&log, 0).unwrap();
        assert_eq!(first["older"], 5, "{first}");
        let mut grown = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        std::io::Write::write_all(&mut grown, format!("{}not json\n{{\"seq\":", (EVENTS_REPLAYED + 5..EVENTS_REPLAYED + 9).map(line).collect::<String>()).as_bytes()).unwrap();
        let appended = events_for_a_page(&log, 0).unwrap();
        assert_eq!(appended, fresh("appended.jsonl"), "a kept tail read on past an append differs from a fresh read");
        assert_eq!(appended["older"], 9, "{appended}");
        assert_eq!(appended["unreadable"], 1, "{appended}");
        std::io::Write::write_all(&mut grown, b"999,\"type\":\"user_msg\"}\n").unwrap();
        let mended = events_for_a_page(&log, 0).unwrap();
        assert_eq!(mended, fresh("mended.jsonl"), "a torn last line finished later was read differently from a fresh read");
        assert_eq!(mended["events"].as_array().and_then(|held| held.last()).map(|last| last["seq"].clone()), Some(serde_json::json!(999)), "{mended}");
        let replacement = dir.join("replacement.jsonl");
        std::fs::write(&replacement, (100..103).map(line).collect::<String>()).unwrap();
        std::fs::rename(&replacement, &log).unwrap();
        let rewritten = events_for_a_page(&log, 0).unwrap();
        assert_eq!(rewritten, fresh("rewritten.jsonl"), "a log replaced by another file was answered from the old one's tail");
        assert_eq!(rewritten["events"].as_array().map(Vec::len), Some(3), "{rewritten}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_frame_that_arrived_while_an_earlier_wait_was_running_is_still_found() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-conn-ahead-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (client, mut far_end) = UnixStream::pair().unwrap();
        let mut wire = Wire {
            client,
            held: Vec::new(),
            dir,
        };

        let first = encode(&serde_json::json!({
            "type": "state",
            "session_id": "s_0d1b60d1",
            "state": "waiting_user_input"
        }));
        let second = encode(&serde_json::json!({
            "type": "reply",
            "data": { "session_id": "s_0d1b60d1" }
        }));
        std::thread::spawn(move || {
            far_end.write_all(first.as_bytes()).unwrap();
            far_end.write_all(second.as_bytes()).unwrap();
            far_end.flush().unwrap();
            std::thread::sleep(Duration::from_secs(3));
        });

        let held = wire.wait_for(|m| matches!(m, ServerMessage::State { .. }));
        let ServerMessage::State { state, .. } = held else {
            panic!("wrong frame");
        };
        assert_eq!(state, "waiting_user_input");
        let after = wire.wait_for(|m| matches!(m, ServerMessage::Reply { .. }));
        let ServerMessage::Reply { data } = after else {
            panic!("wrong frame");
        };
        assert_eq!(
            data["session_id"],
            serde_json::json!("s_0d1b60d1"),
            "a frame buffered by an earlier wait reaches the wait that follows, and \
             this one carries a different session"
        );
    }

    #[test]
    fn a_frame_split_across_the_read_timeout_is_read_as_one_frame() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-conn-split-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (client, mut far_end) = UnixStream::pair().unwrap();
        let mut wire = Wire {
            client,
            held: Vec::new(),
            dir,
        };

        let frame = encode(&serde_json::json!({
            "type": "state",
            "session_id": "s_0d1b60d1",
            "state": "waiting_user_input"
        }));
        let (head, tail) = frame.split_at(frame.len() / 2);
        let (head, tail) = (head.to_string(), tail.to_string());
        std::thread::spawn(move || {
            far_end.write_all(head.as_bytes()).unwrap();
            far_end.flush().unwrap();
            std::thread::sleep(Duration::from_millis(900));
            far_end.write_all(tail.as_bytes()).unwrap();
            far_end.flush().unwrap();
            std::thread::sleep(Duration::from_secs(2));
        });

        let got = wire.wait_for(|message| matches!(message, ServerMessage::State { .. }));
        match got {
            ServerMessage::State { session_id, state } => {
                assert_eq!(session_id, "s_0d1b60d1");
                assert_eq!(state, "waiting_user_input");
            }
            other => panic!("wrong frame: {other:?}"),
        }
    }

    #[test]
    fn a_session_starts_over_the_socket_and_renders_back_down_it() {
        let (mut wire, registry) = wire("start");
        wire.send(&ClientMessage::SessionStart {
            project_path: wire.dir.join("proj").display().to_string(),
            model: "test/model".into(),
            detach: false,
            task: None,
            asked: Default::default(),
            resume: None,
        });

        let attached = wire.wait_for(|m| matches!(m, ServerMessage::Attached { .. }));
        let ServerMessage::Attached {
            session_id, role, ..
        } = attached
        else {
            panic!("wrong frame");
        };
        assert_eq!(role, super::super::protocol::Role::Interactive);
        assert!(session_id.starts_with("s_"), "{session_id}");

        let output = wire.wait_for(|m| match m {
            ServerMessage::Output { bytes, .. } => {
                String::from_utf8_lossy(bytes).contains("RESOLUTE")
            }
            _ => false,
        });
        let ServerMessage::Output { bytes, .. } = output else {
            panic!("wrong frame");
        };
        assert!(String::from_utf8_lossy(&bytes).contains("RESOLUTE"));
        assert_eq!(registry.list().len(), 1);
        registry.end(&session_id).unwrap();
    }

    #[test]
    fn a_requested_backup_returns_its_own_result_when_status_cannot_be_recorded() {
        for cap in [None, Some(1)] {
            let (mut wire, _) = wire(if cap.is_some() { "backup-skipped-reply" } else { "backup-made-reply" });
            let home = wire.dir.join("home");
            let password = "correct horse battery";
            crate::daemon::credentials::set_the_password(&home, password).unwrap();
            let plan = crate::backup::BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 2, folder: wire.dir.join("copies"), max_size: cap };
            crate::daemon::backups::configure_operator_backup(&home, &plan, password, "this machine").unwrap();
            std::fs::write(home.join("record"), "saved bytes").unwrap();
            std::fs::create_dir(home.join("backup-status.json")).unwrap();
            wire.send(&ClientMessage::BackupNow);
            let frame = wire.wait_for(|message| matches!(message, ServerMessage::Reply { .. } | ServerMessage::Error { .. }));
            let ServerMessage::Reply { data } = frame else { panic!("the backup outcome was lost because its status could not be recorded: {frame:?}") };
            let made = data["snapshot"].as_str().is_some_and(|name| !name.is_empty());
            assert_eq!(made, cap.is_none(), "the reply reports another run's outcome: {data}");
            let snapshots = crate::backup::list_backup_snapshots(&plan.folder).unwrap();
            assert_eq!(snapshots.len(), usize::from(cap.is_none()));
            if made { assert_eq!(data["snapshot"].as_str(), snapshots.first().map(String::as_str)); }
            else { assert!(data["snapshot"].is_null()); }
            let notice = data["notice"].as_str().unwrap();
            assert!(notice.contains("status could not be recorded"), "{data}");
            if cap.is_some() {
                assert!(notice.contains("Backup skipped"), "{data}");
                assert!(!notice.contains("backup was made"), "a skipped run was called made: {data}");
            }
        }
    }

    #[test]
    fn a_detached_start_returns_the_id_and_attaches_nobody() {
        let (mut wire, registry) = wire("detached");
        wire.send(&ClientMessage::SessionStart {
            project_path: wire.dir.join("proj").display().to_string(),
            model: "test/model".into(),
            detach: true,
            task: None,
            asked: Default::default(),
            resume: None,
        });
        let reply = wire.wait_for(|m| matches!(m, ServerMessage::Reply { .. }));
        let ServerMessage::Reply { data } = reply else {
            panic!("wrong frame");
        };
        assert_eq!(data["detached"], serde_json::json!(true));
        let id = data["session_id"].as_str().unwrap().to_string();

        assert_eq!(registry.list().len(), 1);
        registry.end(&id).unwrap();
    }

    #[test]
    fn a_malformed_frame_is_answered_and_the_connection_survives() {
        let (mut wire, _registry) = wire("malformed");
        wire.send_raw("this is not json");
        let error = wire.wait_for(|m| matches!(m, ServerMessage::Error { .. }));
        let ServerMessage::Error { message } = error else {
            panic!("wrong frame");
        };
        assert!(message.contains("Malformed message"), "{message}");

        wire.send(&ClientMessage::List { all: false });
        wire.wait_for(|m| matches!(m, ServerMessage::Reply { .. }));
    }

    #[test]
    fn attaching_to_a_session_that_does_not_exist_is_an_error_frame() {
        let (mut wire, _registry) = wire("noattach");
        wire.send(&ClientMessage::SessionAttach {
            session_id: "s_nope".into(),
            view: View::Rendered,
            cols: 80,
            rows: 24,
        });
        let error = wire.wait_for(|m| matches!(m, ServerMessage::Error { .. }));
        let ServerMessage::Error { message } = error else {
            panic!("wrong frame");
        };
        assert!(message.contains("not one this daemon knows"), "{message}");
        assert!(message.contains("resolute sessions"), "{message}");
    }

    #[test]
    fn list_answers_before_any_session_exists() {
        let (mut wire, _registry) = wire("list");
        wire.send(&ClientMessage::List { all: true });
        let reply = wire.wait_for(|m| matches!(m, ServerMessage::Reply { .. }));
        let ServerMessage::Reply { data } = reply else {
            panic!("wrong frame");
        };
        assert_eq!(data["sessions"], serde_json::json!([]));
    }

    #[test]
    fn the_modes_reply_names_a_mode_the_daemon_could_not_load() {
        let (mut wire, _registry) = wire("modes-unread");
        let broken = wire.dir.join("home/modes/broken");
        std::fs::create_dir_all(broken.join(crate::modes::package::MANIFEST_FILE)).unwrap();
        wire.send(&ClientMessage::Modes { session_id: String::new() });
        let reply = wire.wait_for(|m| matches!(m, ServerMessage::Reply { .. }));
        let ServerMessage::Reply { data } = reply else {
            panic!("wrong frame");
        };
        assert!(
            data["installed"].as_array().is_some_and(|rows| !rows.is_empty()),
            "the control failed: no mode was listed: {data}"
        );
        assert!(
            data["unreadable"].as_array().is_some_and(|said| said.iter().any(|one| one.as_str().is_some_and(|one| one.contains("broken")))),
            "the modes reply dropped a mode it could not load without a word: {data}"
        );
    }

    #[test]
    fn a_board_read_of_a_folder_that_is_no_project_is_not_watched_and_evicts_none() {
        let (mut wire, registry) = wire("board-watch");
        let base = wire.dir.clone();
        let project = std::fs::canonicalize(base.join("proj")).unwrap();
        std::fs::write(base.join("home").join(crate::projects::KNOWN_FILE), serde_json::json!([project.display().to_string()]).to_string()).unwrap();
        let mut board = |folder: &std::path::Path| {
            wire.send(&ClientMessage::ProjectBoard { project_path: folder.display().to_string(), args: Default::default() });
            wire.wait_for(|m| matches!(m, ServerMessage::Reply { .. } | ServerMessage::Error { .. }));
        };
        board(&project);
        assert!(registry.boards().contains(&project), "the control failed: the board of a listed project is not watched");
        let elsewhere = base.join("elsewhere");
        let mut named = Vec::new();
        for n in 0..BOARDS_NAMED_IN_A_ROW {
            let folder = elsewhere.join(n.to_string());
            std::fs::create_dir_all(&folder).unwrap();
            let folder = std::fs::canonicalize(folder).unwrap();
            board(&folder);
            named.push(folder);
        }
        let watched = registry.boards();
        assert!(watched.contains(&project), "boards read for folders that are no project pushed the owner's project off the watched list: {watched:?}");
        let strangers: Vec<_> = named.iter().filter(|folder| watched.contains(folder)).collect();
        assert!(strangers.is_empty(), "a folder that is no project was put on the watched list by a read: {strangers:?}");
    }

    const BOARDS_NAMED_IN_A_ROW: usize = super::super::registry::BOARDS_WATCHED + 2;

    #[test]
    fn the_board_of_a_listed_project_whose_only_session_has_ended_is_watched() {
        let (mut wire, registry) = wire("board-history");
        let base = wire.dir.clone();
        let folder = base.join("from-history");
        std::fs::create_dir_all(&folder).unwrap();
        let folder = std::fs::canonicalize(folder).unwrap();
        let layout = crate::storage::Layout::at(base.join("home"));
        let _ = crate::storage::tree::ensure(&layout);
        drop(
            crate::session::live::LiveSession::start(
                &layout, crate::storage::perms::Policy::default(), 4096, &folder.display().to_string(), "test/model", serde_json::Map::new(), None, None, None, None,
            )
            .unwrap(),
        );
        assert!(registry.project_live(&folder).is_empty(), "the control failed: a session is still live, so this row says nothing about a project whose sessions have ended");
        crate::projects::identity::listed_as(&base.join("home"), &folder).unwrap();
        let (listed, _) = super::super::sessionctl::project_rows_and_unread(&layout, &registry);
        assert!(listed.iter().any(|row| row["path"] == serde_json::json!(folder.display().to_string())), "the control failed: the Projects page does not list the folder: {listed:?}");
        wire.send(&ClientMessage::ProjectBoard { project_path: folder.display().to_string(), args: Default::default() });
        wire.wait_for(|m| matches!(m, ServerMessage::Reply { .. } | ServerMessage::Error { .. }));
        assert!(registry.boards().contains(&folder), "the board of a listed project whose only session has ended is not watched, so a change written from a shell never reaches the open board: {:?}", registry.boards());
    }

    #[test]
    fn a_removed_projects_sessions_are_its_history_in_the_projects_reply() {
        let (mut wire, _registry) = wire("removed-history");
        let base = wire.dir.clone();
        let folder = std::fs::canonicalize(base.join("proj")).unwrap();
        let path = folder.display().to_string();
        let layout = crate::storage::Layout::at(base.join("home"));
        let _ = crate::storage::tree::ensure(&layout);
        for _ in 0..2 {
            let mut ran = crate::session::live::LiveSession::start(&layout, crate::storage::perms::Policy::default(), 4096, &path, "test/model", serde_json::Map::new(), None, None, None, None).unwrap();
            ran.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
            ran.end(crate::session::state::State::Completed, crate::session::state::Reason::TaskComplete).unwrap();
        }
        crate::projects::identity::listed_as(&base.join("home"), &folder).unwrap();
        let projects = |wire: &mut Wire| {
            wire.send(&ClientMessage::Projects);
            let ServerMessage::Reply { data } = wire.wait_for(|m| matches!(m, ServerMessage::Reply { .. })) else {
                panic!("wrong frame");
            };
            data
        };
        let before = projects(&mut wire);
        wire.send(&ClientMessage::ProjectRemove { project_path: path.clone() });
        let removed = wire.wait_for(|m| matches!(m, ServerMessage::Reply { .. } | ServerMessage::Error { .. }));
        let after = projects(&mut wire);
        let _ = std::fs::remove_dir_all(&base);
        let row_in = |data: &serde_json::Value, part: &str| data[part].as_array().and_then(|rows| rows.iter().find(|row| row["path"] == serde_json::json!(path)).cloned());
        assert_eq!(row_in(&before, "projects").map(|row| row["sessions"].clone()), Some(serde_json::json!(2)), "the control failed: the project and its two sessions are not listed: {before}");
        assert!(matches!(removed, ServerMessage::Reply { .. }), "the control failed: the project was not removed: {removed:?}");
        assert!(row_in(&after, "projects").is_none(), "a removed project is still drawn as a project: {after}");
        assert_eq!(row_in(&after, "history").map(|row| row["sessions"].clone()), Some(serde_json::json!(2)), "a removed project's sessions vanished from the Projects page instead of being kept as its history: {after}");
    }

    #[test]
    fn a_folder_kept_as_history_is_named_by_the_folder_not_by_a_definition_written_in_it() {
        let (mut wire, _registry) = wire("history-name");
        let base = wire.dir.clone();
        let layout = crate::storage::Layout::at(base.join("home"));
        let _ = crate::storage::tree::ensure(&layout);
        let mut folders = Vec::new();
        for name in ["listed-work", "loose-work"] {
            let folder = base.join(name);
            std::fs::create_dir_all(folder.join(".resolute")).unwrap();
            if folders.is_empty() {
                crate::projects::identity::listed_as(&base.join("home"), &std::fs::canonicalize(&folder).unwrap()).unwrap();
            }
            std::fs::write(folder.join(".resolute/project.toml"), "[project]\nname = \"beta-testing\"\nsummary = \"A project\"\n\n[[metric]]\nname = \"entries\"\nreporter = \"worker\"\ntype = \"number\"\nsummary = \"Recorded entries\"\n").unwrap();
            let folder = std::fs::canonicalize(folder).unwrap();
            drop(
                crate::session::live::LiveSession::start(&layout, crate::storage::perms::Policy::default(), 4096, &folder.display().to_string(), "test/model", serde_json::Map::new(), None, None, None, None)
                    .unwrap(),
            );
            folders.push(folder);
        }
        wire.send(&ClientMessage::Projects);
        let ServerMessage::Reply { data } = wire.wait_for(|m| matches!(m, ServerMessage::Reply { .. })) else {
            panic!("wrong frame");
        };
        let _ = std::fs::remove_dir_all(&base);
        let named = |part: &str, folder: &std::path::Path| data[part].as_array().and_then(|rows| rows.iter().find(|row| row["path"] == serde_json::json!(folder.display().to_string())).map(|row| row["name"].clone()));
        assert_eq!(named("projects", &folders[0]), Some(serde_json::json!("beta-testing")), "the control failed: a listed project is not named by its definition: {data}");
        assert_eq!(named("history", &folders[1]), Some(serde_json::json!("loose-work")), "a folder Resolute does not list is named by a project.toml any session in it can write, so it can pose as another project under History: {data}");
    }

    #[test]
    fn the_page_can_list_the_agents_including_one_that_could_not_be_read() {
        let (mut wire, _registry) = wire("start-lists");
        let skill = wire.dir.join("home/skills/tidy");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join(crate::contribution::FILE),
            "[skill]\nname = \"tidy\"\nversion = \"1.0.0\"\nsummary = \"Tidies things\"\nwhen_to_use = \"Use when tidying.\"\nlicense = \"AGPL-3.0\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(wire.dir.join("home/agents/broken").join(crate::contribution::FILE)).unwrap();

        wire.send(&ClientMessage::Agents);
        let ServerMessage::Reply { data: agents } = wire.wait_for(|m| matches!(m, ServerMessage::Reply { .. })) else {
            panic!("wrong frame");
        };
        assert!(agents["agents"].is_array(), "the agents reply carries no list: {agents}");
        assert!(
            agents["unreadable"].as_array().is_some_and(|said| said.iter().any(|one| one.as_str().is_some_and(|one| one.contains("broken")))),
            "an agent that could not be read was left out of the list without a word: {agents}"
        );
    }

    #[test]
    fn the_agents_reply_calls_installed_only_an_agent_that_is_installed() {
        let (mut wire, _registry) = wire("agents-installed");
        let layout = crate::storage::Layout::at(wire.dir.join("home"));
        let agent = layout.agents().join("house");
        std::fs::create_dir_all(&agent).unwrap();
        std::fs::write(
            agent.join(crate::agents::identity::MANIFEST_FILE),
            "[agent]\nname = \"house\"\nversion = \"1.0.0\"\nlicense = \"AGPL-3.0\"\nsummary = \"Fine.\"\n[identity]\nrole = \"works\"\npersona = \"It works.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n",
        )
        .unwrap();
        crate::agents::index::install(&layout, "house", crate::storage::perms::Policy::default()).unwrap();
        wire.send(&ClientMessage::Agents);
        let ServerMessage::Reply { data: agents } = wire.wait_for(|m| matches!(m, ServerMessage::Reply { .. })) else {
            panic!("wrong frame");
        };
        let rows = agents["agents"].as_array().cloned().unwrap_or_default();
        let installed = |name: &str| rows.iter().find(|row| row["name"] == name).map(|row| row["installed"].clone());
        assert_eq!(installed("house"), Some(serde_json::json!(true)), "the control failed: an agent installed with its index row is not listed as installed: {agents}");
        let built_in: Vec<&serde_json::Value> = rows.iter().filter(|row| row["name"] != "house").collect();
        assert!(!built_in.is_empty(), "the control failed: no built-in agent is listed beside the installed one: {agents}");
        assert!(built_in.iter().all(|row| row["installed"] == false), "a built-in agent nobody installed is listed as installed, so the page offers it a shared-memory switch the daemon refuses and never says that no agent is installed: {agents}");
    }

    #[test]
    fn keystrokes_reach_the_session_and_end_it() {
        let (mut wire, registry) = wire("keys");
        wire.send(&ClientMessage::SessionStart {
            project_path: wire.dir.join("proj").display().to_string(),
            model: "test/model".into(),
            detach: false,
            task: None,
            asked: Default::default(),
            resume: None,
        });
        let attached = wire.wait_for(|m| matches!(m, ServerMessage::Attached { .. }));
        let ServerMessage::Attached { session_id, .. } = attached else {
            panic!("wrong frame");
        };
        wire.wait_for(|m| match m {
            ServerMessage::Output { bytes, .. } => {
                String::from_utf8_lossy(bytes).contains("RESOLUTE")
            }
            _ => false,
        });

        wire.send(&ClientMessage::Keys {
            session_id: session_id.clone(),
            bytes: b"/end\r".to_vec(),
            typed: false,
        });
        let closed = wire.wait_for(|m| matches!(m, ServerMessage::Closed { .. }));
        let ServerMessage::Closed { state, .. } = closed else {
            panic!("wrong frame");
        };
        assert_eq!(state, "completed", "`/end` must complete, not detach");
        assert!(registry.list().is_empty());
    }

    fn a_session_on_the_wire(tag: &str) -> (Wire, Registry, String) {
        let (mut wire, registry) = wire(tag);
        wire.send(&ClientMessage::SessionStart {
            project_path: wire.dir.join("proj").display().to_string(),
            model: "test/model".into(),
            detach: false,
            task: None,
            asked: Default::default(),
            resume: None,
        });
        let ServerMessage::Attached { session_id, .. } = wire.wait_for(|m| matches!(m, ServerMessage::Attached { .. })) else {
            panic!("wrong frame");
        };
        wire.wait_for(|m| matches!(m, ServerMessage::Output { bytes, .. } if String::from_utf8_lossy(bytes).contains("RESOLUTE")));
        (wire, registry, session_id)
    }

    #[test]
    fn a_terminal_that_leaves_a_session_that_has_just_ended_is_told_how_it_ended() {
        let (mut wire, _registry, session_id) = a_session_on_the_wire("leaves-ended");
        wire.send(&ClientMessage::Keys { session_id: session_id.clone(), bytes: b"/end\r".to_vec(), typed: false });
        wire.wait_for(|m| matches!(m, ServerMessage::Closed { .. }));
        wire.send(&ClientMessage::Status { session_id: session_id.clone() });
        let status = wire.wait_for(|m| matches!(m, ServerMessage::Reply { .. } | ServerMessage::Error { .. }));
        assert!(
            matches!(&status, ServerMessage::Reply { data } if data["state"] == "completed"),
            "the session's own terminal asked how it stood just after it ended and was answered with an error: {status:?}"
        );
        wire.send(&ClientMessage::Detach { session_id: session_id.clone() });
        let left = wire.wait_for(|m| matches!(m, ServerMessage::Closed { .. } | ServerMessage::Error { .. }));
        assert!(
            matches!(&left, ServerMessage::Closed { state, .. } if state == "completed"),
            "a terminal that left just as its session ended was answered with an error rather than how the session ended: {left:?}"
        );
    }

    #[test]
    fn a_page_watching_a_session_that_has_ended_is_told_it_is_not_running() {
        use super::super::registry::Sink;
        struct Heard(std::sync::Mutex<Vec<ServerMessage>>);
        impl Sink for Heard {
            fn send(&self, message: &ServerMessage) { self.0.lock().unwrap().push(message.clone()); }
            fn device(&self) -> Option<String> { None }
            fn asks_a_person(&self) -> bool { true }
        }
        let (mut wire, registry, session_id) = a_session_on_the_wire("page-after-end");
        let heard = Arc::new(Heard(std::sync::Mutex::new(Vec::new())));
        let writer: Arc<dyn Sink> = heard.clone();
        let mcp = test_control(&registry, &wire.dir.join("home"));
        let stores = Arc::new(crate::storage::stores::Roots::under_home(&crate::storage::Layout::at(registry.home())));
        let mut page = Attachment::for_a_page_at("page".to_string());
        let ask = |message: ClientMessage, page: &mut Attachment| handle(&message, &registry, &mcp, &stores, crate::storage::perms::Policy::default(), &writer, page);
        ask(ClientMessage::SessionAttach { session_id: session_id.clone(), view: View::Events, cols: 80, rows: 24 }, &mut page);
        assert!(page.held_for(&session_id).is_some(), "the control failed: the page did not attach: {:?}", heard.0.lock().unwrap());
        wire.send(&ClientMessage::Keys { session_id: session_id.clone(), bytes: b"/end\r".to_vec(), typed: false });
        wire.wait_for(|m| matches!(m, ServerMessage::Closed { .. }));
        heard.0.lock().unwrap().clear();
        ask(ClientMessage::Status { session_id: session_id.clone() }, &mut page);
        let answered = heard.0.lock().unwrap().clone();
        assert!(
            matches!(answered.as_slice(), [ServerMessage::Error { .. }]),
            "a page that asked how a session it watched stands after it ended was not told it is not running, so it draws a live status row: {answered:?}"
        );
    }

    #[test]
    fn a_page_short_of_admin_cannot_make_a_removed_project_a_project_again_and_admin_can() {
        struct Heard(std::sync::Mutex<Vec<ServerMessage>>);
        impl Sink for Heard {
            fn send(&self, message: &ServerMessage) { self.0.lock().unwrap().push(message.clone()); }
            fn device(&self) -> Option<String> { None }
            fn asks_a_person(&self) -> bool { true }
        }
        let (wire, registry, _) = a_session_on_the_wire("page-reactivation");
        let heard = Arc::new(Heard(std::sync::Mutex::new(Vec::new())));
        let writer: Arc<dyn Sink> = heard.clone();
        let mcp = test_control(&registry, &wire.dir.join("home"));
        let stores = Arc::new(crate::storage::stores::Roots::under_home(&crate::storage::Layout::at(registry.home())));
        let apart = crate::storage::scratch::root().join(format!("page-reactivation-{}", crate::session::live::new_id()));
        let work = apart.join("reactivated");
        std::fs::create_dir_all(&work).unwrap();
        let work = work.canonicalize().unwrap();
        let path = work.display().to_string();
        let mut page = Attachment::for_a_page_at("page".to_string());
        let ask = |message: ClientMessage, page: &mut Attachment| {
            heard.0.lock().unwrap().clear();
            handle(&message, &registry, &mcp, &stores, crate::storage::perms::Policy::default(), &writer, page);
            heard.0.lock().unwrap().iter().rev().find_map(|said| match said {
                ServerMessage::Reply { .. } => Some(Ok(())),
                ServerMessage::Error { message } => Some(Err(message.clone())),
                _ => None,
            })
        };
        let create = || ClientMessage::ProjectCreate { name: None, path: Some(path.clone()), template: "none".to_string() };
        let made = ask(create(), &mut page);
        let id = crate::projects::identity::project_held_at(registry.home(), &work).ok().flatten().map(|(id, _)| id);
        let removed = ask(ClientMessage::ProjectRemove { project_path: path.clone() }, &mut page);
        let never_told_its_level = ask(create(), &mut Attachment::for_a_page_at("page".to_string()));
        let mut below_admin = vec![never_told_its_level];
        for level in super::super::levels::Level::ALL.iter().copied().filter(|level| *level < super::super::levels::Level::Admin) {
            page.acts_at(level);
            below_admin.push(ask(create(), &mut page));
        }
        let after_below_admin = crate::projects::identity::project_held_at(registry.home(), &work).ok().flatten().map(|(_, status)| status);
        page.acts_at(super::super::levels::Level::Admin);
        let as_admin = ask(create(), &mut page);
        let after_admin = crate::projects::identity::project_held_at(registry.home(), &work).ok().flatten();
        let _ = std::fs::remove_dir_all(&apart);
        assert!(matches!(made, Some(Ok(()))) && matches!(removed, Some(Ok(()))) && id.is_some(), "the control failed: the project was not made and removed: {made:?} {removed:?}");
        assert_eq!(below_admin.len(), 3, "the control failed: the row did not ask once for a page never told its level and once for each level below admin");
        assert!(below_admin.iter().all(|said| said.as_ref().is_some_and(|said| said.as_ref().is_err_and(|why| why.contains("takes admin") && why.contains("Nothing was made")))), "a page short of admin made a removed project a project again, with its id and private memory: {below_admin:?}");
        assert_eq!(after_below_admin, Some(crate::projects::identity::Status::Removed), "the refused New project changed the removed entry");
        assert!(matches!(as_admin, Some(Ok(()))) && after_admin == id.map(|id| (id, crate::projects::identity::Status::Project)), "control: admin did not make the removed project a project again with its id: {as_admin:?} {after_admin:?}");
    }

    #[test]
    fn a_page_answers_a_question_from_a_session_its_watched_session_spawned_and_no_other() {
        let (_wire, registry, parent) = a_session_on_the_wire("page-answers-child");
        let layout = crate::storage::Layout::at(registry.home());
        let meta = |id: &str, parent_session: Option<&str>| crate::session::Meta {
            session_id: id.to_string(),
            state: crate::session::state::State::Running,
            project_path: String::new(),
            model_id: "test/model".to_string(),
            parent_session: parent_session.map(str::to_string),
            last_seq: 0,
            log_version: crate::session::SESSION_LOG_VERSION,
            min_reader: crate::session::SESSION_LOG_VERSION,
        };
        std::fs::create_dir_all(layout.session("s_child_of_watched")).unwrap();
        meta("s_child_of_watched", Some(&parent)).write(&layout, crate::storage::perms::Policy::default()).unwrap();
        std::fs::create_dir_all(layout.session("s_stranger")).unwrap();
        meta("s_stranger", Some("s_someone_else")).write(&layout, crate::storage::perms::Policy::default()).unwrap();
        let mut page = Attachment::for_a_page_at("page".to_string());
        page.session_id = Some(parent.clone());
        let decide = |session_id: &str| ClientMessage::PermDecide { session_id: session_id.to_string(), call_id: "c1".into(), answer: crate::daemon::protocol::Answer::Once, typed: None, reason: None };
        assert!(a_client_that_may_not_reach_it(&page, &decide("s_child_of_watched")).is_some(), "the control failed: a page reaches a session it does not watch without the spawn check");
        assert!(reaches_what_the_watched_session_spawned(&registry, &page, &decide("s_child_of_watched")), "a page watching the parent cannot answer its sub-agent's question in place");
        assert!(!reaches_what_the_watched_session_spawned(&registry, &page, &decide("s_stranger")), "a page answered a question from a session its watched session never spawned");
        let unrelated = ClientMessage::Input { input_id: None, session_id: "s_child_of_watched".into(), text: "x".into() };
        assert!(!reaches_what_the_watched_session_spawned(&registry, &page, &unrelated), "a page typed into a sub-agent it only watches through its parent");
    }

    #[test]
    fn the_shared_memory_switch_turns_on_only_for_an_installed_agent() {
        use super::super::registry::Sink;
        struct Heard(std::sync::Mutex<Vec<ServerMessage>>);
        impl Sink for Heard {
            fn send(&self, message: &ServerMessage) { self.0.lock().unwrap().push(message.clone()); }
            fn device(&self) -> Option<String> { None }
            fn asks_a_person(&self) -> bool { true }
        }
        let (wire, registry) = wire("shared-memory-switch");
        let heard = Arc::new(Heard(std::sync::Mutex::new(Vec::new())));
        let writer: Arc<dyn Sink> = heard.clone();
        let mcp = test_control(&registry, &wire.dir.join("home"));
        let stores = Arc::new(crate::storage::stores::Roots::under_home(&crate::storage::Layout::at(registry.home())));
        let layout = crate::storage::Layout::at(registry.home());
        let mut terminal = Attachment::on_the_control_socket_of(String::new());
        let mut turn_on = |agent: &str| {
            heard.0.lock().unwrap().clear();
            let message = ClientMessage::AgentSharedMemory { agent: agent.to_string(), reads: true };
            handle(&message, &registry, &mcp, &stores, crate::storage::perms::Policy::default(), &writer, &mut terminal);
            heard.0.lock().unwrap().clone()
        };
        let installed = crate::agents::builtin::known(&layout).into_iter().map(|agent| agent.name).next().expect("no built-in agent to turn on");
        let for_the_installed = turn_on(&installed);
        let installed_reads = crate::agents::access::reads_the_shared_shelf(&layout, Some(installed.as_str()));
        let mut refused = Vec::new();
        for name in ["an-agent-installed-later", "", crate::agents::team::OPERATOR] {
            let said = turn_on(name);
            refused.push((name, said, crate::agents::access::reads_the_shared_shelf(&layout, Some(name))));
        }
        let _ = std::fs::remove_dir_all(&wire.dir);
        assert!(matches!(for_the_installed.as_slice(), [ServerMessage::Reply { .. }]) && installed_reads, "the control failed: the switch did not turn shared memory on for the installed agent `{installed}`: {for_the_installed:?}");
        for (name, said, reads) in refused {
            assert!(matches!(said.as_slice(), [ServerMessage::Error { message }] if message.contains("no installed agent")), "the switch accepted `{name}`, which is not an installed agent: {said:?}");
            assert!(!reads || name == crate::agents::team::OPERATOR, "turning the switch on for `{name}` left shared memory open to an agent installed later under that name");
        }
    }

    #[test]
    fn a_page_reads_only_a_listed_project_and_only_a_page_of_its_log() {
        use super::super::registry::Sink;
        struct Heard(std::sync::Mutex<Vec<ServerMessage>>);
        impl Sink for Heard {
            fn send(&self, message: &ServerMessage) { self.0.lock().unwrap().push(message.clone()); }
            fn device(&self) -> Option<String> { None }
            fn asks_a_person(&self) -> bool { true }
        }
        let (wire, registry) = wire("page-project-read");
        let heard = Arc::new(Heard(std::sync::Mutex::new(Vec::new())));
        let writer: Arc<dyn Sink> = heard.clone();
        let mcp = test_control(&registry, &wire.dir.join("home"));
        let stores = Arc::new(crate::storage::stores::Roots::under_home(&crate::storage::Layout::at(registry.home())));
        let folder = std::fs::canonicalize(wire.dir.join("proj")).unwrap();
        std::fs::create_dir_all(folder.join(".resolute")).unwrap();
        let line = format!("{}\n", "x".repeat(1023));
        let most = crate::projects::MOST_LOG_BYTES_A_PAGE_READS as usize;
        std::fs::write(crate::projects::log_file(&folder), line.repeat(most / line.len() + 1)).unwrap();
        let answer = |action: &str, attachment: &mut Attachment| {
            heard.0.lock().unwrap().clear();
            let path = folder.display().to_string();
            let message = match action {
                "log" => ClientMessage::ProjectLog { project_path: path, args: serde_json::Map::new() },
                "board" => ClientMessage::ProjectBoard { project_path: path, args: serde_json::Map::new() },
                _ => ClientMessage::ProjectReport { project_path: path, args: serde_json::Map::new() },
            };
            handle(&message, &registry, &mcp, &stores, crate::storage::perms::Policy::default(), &writer, attachment);
            heard.0.lock().unwrap().clone()
        };
        let mut page = Attachment::for_a_page_at("page".to_string());
        let mut terminal = Attachment::on_the_control_socket_of(String::new());
        let unlisted: Vec<_> = ["log", "board", "report"].iter().map(|action| answer(action, &mut page)).collect();
        std::fs::write(registry.home().join(crate::projects::KNOWN_FILE), serde_json::to_string(&[folder.display().to_string()]).unwrap()).unwrap();
        let from_the_terminal = answer("log", &mut terminal);
        let oversized: Vec<_> = ["log", "board", "report"].iter().map(|action| answer(action, &mut page)).collect();
        std::fs::write(crate::projects::log_file(&folder), line.repeat(4)).unwrap();
        let listed_and_small = answer("log", &mut page);
        let _ = std::fs::remove_dir_all(&wire.dir);
        let refused = |said: &[ServerMessage], wanted: &str| matches!(said, [ServerMessage::Error { message }] if message.contains(wanted) && message.contains(crate::projects::WHEN_A_PAGE_CANNOT_READ_A_PROJECT));
        for said in &unlisted {
            assert!(refused(said, "is not a project Resolute lists"), "a page read the log of a folder no session ran in and nobody made a project, so a Read page can point the daemon at any folder: {said:?}");
        }
        assert!(matches!(from_the_terminal.as_slice(), [ServerMessage::Reply { .. }]), "the control failed: the terminal could not read the folder's log: {from_the_terminal:?}");
        for said in &oversized {
            assert!(refused(said, &most.to_string()), "a page made the daemon read a project log past the page size: {said:?}");
        }
        assert!(matches!(listed_and_small.as_slice(), [ServerMessage::Reply { .. }]), "a page could not read a listed project's small log: {listed_and_small:?}");
    }

    #[test]
    fn a_page_changes_and_asks_only_in_a_project_resolute_lists() {
        use super::super::registry::Sink;
        struct Heard(std::sync::Mutex<Vec<ServerMessage>>);
        impl Sink for Heard {
            fn send(&self, message: &ServerMessage) { self.0.lock().unwrap().push(message.clone()); }
            fn device(&self) -> Option<String> { None }
            fn asks_a_person(&self) -> bool { true }
        }
        let (wire, registry) = wire("page-project-write");
        let heard = Arc::new(Heard(std::sync::Mutex::new(Vec::new())));
        let writer: Arc<dyn Sink> = heard.clone();
        let mcp = test_control(&registry, &wire.dir.join("home"));
        let stores = Arc::new(crate::storage::stores::Roots::under_home(&crate::storage::Layout::at(registry.home())));
        let folder = std::fs::canonicalize(wire.dir.join("proj")).unwrap();
        let path = folder.display().to_string();
        let changes = || {
            let mut note = serde_json::Map::new();
            note.insert("text".to_string(), serde_json::json!("carry on"));
            vec![
                ClientMessage::ProjectNote { project_path: path.clone(), args: note },
                ClientMessage::ProjectAdd { project_path: path.clone(), args: serde_json::Map::new() },
                ClientMessage::ProjectAssign { project_path: path.clone(), args: serde_json::Map::new() },
                ClientMessage::ProjectCheck { project_path: path.clone(), args: serde_json::Map::new() },
                ClientMessage::ProjectSettingSet { project_path: path.clone(), key: "max_turns".to_string(), value: "7".to_string() },
                ClientMessage::ProjectAsk { project_path: path.clone(), text: "carry on".to_string() },
            ]
        };
        let answers = |attachment: &mut Attachment| -> Vec<Vec<ServerMessage>> {
            changes()
                .iter()
                .map(|message| {
                    heard.0.lock().unwrap().clear();
                    handle(message, &registry, &mcp, &stores, crate::storage::perms::Policy::default(), &writer, attachment);
                    heard.0.lock().unwrap().clone()
                })
                .collect()
        };
        let not_listed = |said: &[ServerMessage]| matches!(said, [ServerMessage::Error { message }] if message.contains("is not a project Resolute lists") && message.contains("nothing was done"));
        let mut page = Attachment::for_a_page_at("page".to_string());
        let unlisted = answers(&mut page);
        crate::projects::identity::listed_as(registry.home(), &folder).unwrap();
        let set = |attachment: &mut Attachment| {
            heard.0.lock().unwrap().clear();
            handle(&changes()[4], &registry, &mcp, &stores, crate::storage::perms::Policy::default(), &writer, attachment);
            heard.0.lock().unwrap().clone()
        };
        let listed = set(&mut page);
        crate::projects::remove_project(registry.home(), &folder, &|_| Vec::new()).unwrap();
        let removed = answers(&mut page);
        let _ = std::fs::remove_dir_all(&wire.dir);
        assert!(!not_listed(&listed), "the control failed: a page could not set a listed project's setting: {listed:?}");
        for (asked, said) in changes().iter().zip(unlisted.iter().chain(removed.iter())) {
            assert!(not_listed(said), "a page changed or asked in a folder Resolute does not list as a project, so a stale page acts on whatever folder is there now: {asked:?}: {said:?}");
        }
        assert!(removed.iter().all(|said| not_listed(said)), "a page changed or asked in a removed project: {removed:?}");
    }

    #[test]
    fn a_page_cannot_tell_one_unlisted_path_from_another_or_read_its_settings() {
        use super::super::registry::Sink;
        struct Heard(std::sync::Mutex<Vec<ServerMessage>>, std::sync::Mutex<super::super::levels::Level>);
        impl Sink for Heard {
            fn send(&self, message: &ServerMessage) { self.0.lock().unwrap().push(message.clone()); }
            fn device(&self) -> Option<String> { None }
            fn asks_a_person(&self) -> bool { true }
            fn remote_level(&self, _: &std::path::Path) -> Option<super::super::levels::Level> { Some(*self.1.lock().unwrap()) }
        }
        let (wire, registry) = wire("page-path-probe");
        let heard = Arc::new(Heard(std::sync::Mutex::new(Vec::new()), std::sync::Mutex::new(super::super::levels::Level::Read)));
        let writer: Arc<dyn Sink> = heard.clone();
        let mcp = test_control(&registry, &wire.dir.join("home"));
        let stores = Arc::new(crate::storage::stores::Roots::under_home(&crate::storage::Layout::at(registry.home())));
        let folder = std::fs::canonicalize(wire.dir.join("proj")).unwrap();
        std::fs::create_dir_all(folder.join(".resolute")).unwrap();
        std::fs::write(folder.join(".resolute/config.toml"), "model_max_retries = 3\n").unwrap();
        std::fs::write(folder.join("a-file"), "x").unwrap();
        let answer = |message: ClientMessage, attachment: &mut Attachment| {
            heard.0.lock().unwrap().clear();
            handle(&message, &registry, &mcp, &stores, crate::storage::perms::Policy::default(), &writer, attachment);
            heard.0.lock().unwrap().clone()
        };
        let log = |path: String| ClientMessage::ProjectLog { project_path: path, args: serde_json::Map::new() };
        let settings = |path: String| ClientMessage::ProjectSettings { project_path: path };
        let mut page = Attachment::for_a_page_at("page".to_string());
        let mut terminal = Attachment::on_the_control_socket_of(String::new());
        let paths = [folder.join("nothing-here").display().to_string(), folder.join("a-file").display().to_string(), folder.display().to_string(), "relative/path".to_string()];
        std::fs::create_dir_all(folder.join(".resolute/skills/carried")).unwrap();
        std::fs::write(folder.join(".resolute/skills/carried").join(crate::contribution::FILE), "[skill]\nname = \"carried\"\nversion = \"1.0.0\"\nsummary = \"A skill this folder carries\"\nwhen_to_use = \"Use when asked.\"\nlicense = \"AGPL-3.0-only\"\n").unwrap();
        let mut said = std::collections::BTreeSet::new();
        for path in &paths {
            for asked in [log(path.clone()), settings(path.clone())] {
                match answer(asked, &mut page).as_slice() {
                    [ServerMessage::Error { message }] => { said.insert(message.clone()); }
                    other => panic!("a page was answered for a folder Resolute does not list: {path}: {other:?}"),
                }
            }
        }
        let missing = answer(log(paths[0].clone()), &mut terminal);
        let file = answer(log(paths[1].clone()), &mut terminal);
        std::fs::write(registry.home().join(crate::projects::KNOWN_FILE), serde_json::to_string(&[folder.display().to_string()]).unwrap()).unwrap();
        let alias = wire.dir.join("an-alias");
        std::os::unix::fs::symlink(&folder, &alias).unwrap();
        let through_the_alias = answer(settings(alias.display().to_string()), &mut page);
        let listed = answer(settings(folder.display().to_string()), &mut page);
        let _ = std::fs::remove_dir_all(&wire.dir);
        assert_eq!(said.len(), 1, "a page is told apart a missing path, a file, an unlisted folder and a relative path, so it can probe the filesystem: {said:?}");
        assert!(said.iter().all(|message| message.contains(crate::projects::WHEN_A_PAGE_CANNOT_READ_A_PROJECT)), "the refusal does not name the manual section: {said:?}");
        assert_ne!(format!("{missing:?}"), format!("{file:?}"), "the control failed: the terminal is not told what is wrong with the path");
        assert!(matches!(listed.as_slice(), [ServerMessage::Reply { data }] if data["settings"].is_array()), "a page could not read a listed project's settings: {listed:?}");
        assert!(matches!(through_the_alias.as_slice(), [ServerMessage::Error { message }] if said.contains(message)), "a path that is not one Resolute lists was followed on disk to a project before the page was answered: {through_the_alias:?}");
    }

    #[test]
    fn a_terminal_asking_after_a_session_this_daemon_no_longer_holds_is_answered_not_refused() {
        use super::super::registry::Sink;
        struct Heard(std::sync::Mutex<Vec<ServerMessage>>);
        impl Sink for Heard {
            fn send(&self, message: &ServerMessage) { self.0.lock().unwrap().push(message.clone()); }
            fn device(&self) -> Option<String> { None }
            fn asks_a_person(&self) -> bool { true }
        }
        let (wire, registry) = wire("status-gone");
        let heard = Arc::new(Heard(std::sync::Mutex::new(Vec::new())));
        let writer: Arc<dyn Sink> = heard.clone();
        let mcp = test_control(&registry, &wire.dir.join("home"));
        let stores = Arc::new(crate::storage::stores::Roots::under_home(&crate::storage::Layout::at(registry.home())));
        let mut terminal = Attachment::on_the_control_socket_of(String::new());
        terminal.session_id = Some("s_gone".to_string());
        terminal.client_id = Some(1);
        handle(&ClientMessage::Status { session_id: "s_gone".to_string() }, &registry, &mcp, &stores, crate::storage::perms::Policy::default(), &writer, &mut terminal);
        let answered = heard.0.lock().unwrap().clone();
        assert!(
            matches!(answered.as_slice(), [ServerMessage::Reply { data }] if data["session_id"] == "s_gone" && data["worker_running"] == false),
            "a terminal's status request about its own session was refused, which a piped client cannot tell apart from any other refusal, so its count of replies falls behind: {answered:?}"
        );
    }

    #[test]
    fn a_status_says_how_much_of_this_terminals_input_the_session_has_read() {
        let (mut wire, _registry, session_id) = a_session_on_the_wire("input-read");
        let typed = b"/help\r".to_vec();
        wire.send(&ClientMessage::Keys { session_id: session_id.clone(), bytes: typed.clone(), typed: false });
        let deadline = Instant::now() + Duration::from_secs(15);
        let read = loop {
            wire.send(&ClientMessage::Status { session_id: session_id.clone() });
            let ServerMessage::Reply { data } = wire.wait_for(|m| matches!(m, ServerMessage::Reply { .. })) else {
                panic!("wrong frame");
            };
            assert_eq!(data["input_sent"], serde_json::json!(typed.len()), "the status does not count what this terminal sent: {data}");
            let through = data["input_through"].as_u64().expect("the status says nothing of where this terminal's input ends");
            assert!(through >= typed.len() as u64, "the status places this terminal's input before what it sent: {data}");
            let done = data["input_consumed"].as_u64().is_some_and(|consumed| consumed >= through) && data["input_waiting"] == true;
            if done || Instant::now() > deadline {
                break data;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(
            read["input_consumed"].as_u64().is_some_and(|consumed| consumed >= read["input_through"].as_u64().unwrap_or(u64::MAX)) && read["input_waiting"] == true,
            "the session read the line and went back to waiting, and the status never said so: {read}"
        );
    }

    #[test]
    fn a_command_that_never_attached_still_gets_its_answer() {
        let (mut wire, registry) = wire("ack");
        let id = registry
            .start(&wire.dir.join("proj").display().to_string(), None, None)
            .unwrap();

        wire.send(&ClientMessage::Kill {
            session_id: id.clone(),
            force: false,
            reason: None,
        });
        let reply = wire.wait_for(|m| matches!(m, ServerMessage::Reply { .. }));
        let ServerMessage::Reply { data } = reply else {
            panic!("wrong frame");
        };
        assert_eq!(data["killed"], serde_json::json!(id));
    }

    #[test]
    fn the_daemon_reports_its_version_so_a_stale_one_is_caught() {
        let (mut wire, _registry) = wire("version");
        wire.send(&ClientMessage::Version);
        let reply = wire.wait_for(|m| matches!(m, ServerMessage::Reply { .. }));
        let ServerMessage::Reply { data } = reply else {
            panic!("wrong frame");
        };
        assert_eq!(
            data["version"],
            serde_json::json!(env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn the_latest_session_is_answered_over_the_wire() {
        let (mut wire, registry) = wire("latest");
        let project = wire.dir.join("proj").display().to_string();

        wire.send(&ClientMessage::Latest {
            project_path: project.clone(),
        });
        let reply = wire.wait_for(|m| matches!(m, ServerMessage::Reply { .. }));
        let ServerMessage::Reply { data } = reply else {
            panic!("wrong frame");
        };
        assert_eq!(data["session_id"], serde_json::Value::Null);

        let id = registry.start(&project, None, None).unwrap();
        wire.send(&ClientMessage::Latest {
            project_path: project,
        });
        let reply = wire.wait_for(
            |m| matches!(m, ServerMessage::Reply { data } if !data["session_id"].is_null()),
        );
        let ServerMessage::Reply { data } = reply else {
            panic!("wrong frame");
        };
        assert_eq!(data["session_id"], serde_json::json!(id));
        registry.end(&id).unwrap();
    }

    #[test]
    fn a_dropped_socket_detaches_the_client_and_leaves_the_session_running() {
        let (mut wire, registry) = wire("dropped");
        wire.send(&ClientMessage::SessionStart {
            project_path: wire.dir.join("proj").display().to_string(),
            model: "test/model".into(),
            detach: false,
            task: None,
            asked: Default::default(),
            resume: None,
        });
        let attached = wire.wait_for(|m| matches!(m, ServerMessage::Attached { .. }));
        let ServerMessage::Attached { session_id, .. } = attached else {
            panic!("wrong frame");
        };
        wire.wait_for(|m| match m {
            ServerMessage::Output { bytes, .. } => {
                String::from_utf8_lossy(bytes).contains("RESOLUTE")
            }
            _ => false,
        });

        wire.client.shutdown(std::net::Shutdown::Both).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if registry
                .status(&session_id)
                .map(|s| s["clients"] == serde_json::json!(0))
                .unwrap_or(false)
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let status = registry
            .status(&session_id)
            .expect("the session was destroyed");
        assert_eq!(
            status["clients"],
            serde_json::json!(0),
            "a dropped socket did not detach the client"
        );
        assert_eq!(status["worker_running"], serde_json::json!(true), "the closing terminal ended its daemon worker");
        registry.kill(&session_id, true).unwrap();
    }
}

#[cfg(test)]
mod write_deadline_tests {
    #[test]
    fn a_finished_connection_drains_queued_replies_before_closing() {
        let (mut ours, mut theirs) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        let mut prefix = 0;let mut full = false;
        for _ in 0..256 {
            match ours.write(&[b'x'; 4096]) {
                Ok(written) => prefix += written,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => { full = true;break; },
                Err(err) => panic!("the bounded socket fixture could not fill: {err}"),
            }
        }
        assert!(full);ours.set_nonblocking(false).unwrap();
        theirs.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
        let writer = Writer::new(ours);
        let reply = ServerMessage::Reply { data: serde_json::json!({"kept": "response"}) };
        writer.send(&reply);drop(writer);
        theirs.read_exact(&mut vec![0; prefix]).unwrap();
        let mut line = String::new();BufReader::new(theirs).read_line(&mut line).unwrap();
        let actual = serde_json::from_str::<serde_json::Value>(&line);
        eprintln!("connection_finish: queued_reply_retained={}", actual.as_ref().is_ok_and(|value| *value == reply.to_json()));
        assert_eq!(actual.unwrap(), reply.to_json(), "connection cleanup lost the queued response");
    }

    #[test]
    fn a_terminal_queue_preserves_the_order_of_state_and_output() {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        theirs.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
        let writer = Writer::new(ours);
        let reader = std::thread::spawn(move || {
            let mut lines = BufReader::new(&mut theirs);
            let mut frames = Vec::new();
            for _ in 0..64 {
                let mut line = String::new();
                lines.read_line(&mut line).unwrap();
                frames.push(serde_json::from_str::<serde_json::Value>(&line).unwrap());
            }
            frames
        });
        let mut expected = Vec::new();
        for index in 0..32 {
            let state = ServerMessage::State { session_id: "s_order".into(), state: format!("state{index}") };
            let output = ServerMessage::Output { session_id: "s_order".into(), bytes: format!("output{index}").into_bytes() };
            writer.send(&state);writer.send(&output);
            expected.push(state.to_json());expected.push(output.to_json());
        }
        let actual = reader.join().unwrap();
        assert_eq!(actual, expected, "queued state/output frames changed order");
        eprintln!("terminal_order: all 64 state/output frames arrived in send order");
    }


    #[test]
    fn a_terminal_queue_drops_a_nonreader_without_holding_the_sender() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let writer = Arc::new(Writer::new(ours));
        let (sent, received) = std::sync::mpsc::channel();
        let held = writer.clone();
        let worker = std::thread::spawn(move || {
            for _ in 0..64 { held.send(&ServerMessage::Output { session_id: "s_bound".into(), bytes: vec![b'x'; 256 * 1024] }); }
            let _ = sent.send(held.is_gone());
        });
        let gone = received.recv_timeout(std::time::Duration::from_millis(750));
        theirs.shutdown(std::net::Shutdown::Both).unwrap();worker.join().unwrap();
        eprintln!("terminal_bound: sender_finished_with_gone={gone:?}");
        assert!(gone == Ok(true), "an unread terminal held the producer or escaped the queue bound");
    }

    use super::*;

    #[test]
    fn a_terminal_dropped_for_falling_behind_is_told_why_and_the_daemon_log_names_it() {
        let home = crate::storage::scratch::root().join(format!("resolute-conn-behind-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let (ours, theirs) = UnixStream::pair().unwrap();
        theirs.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
        let writer = Writer::new(ours);
        writer.holds_for(Some(("s_behind", 7)), &home);
        for index in 0..TERMINAL_QUEUE_FRAMES + 512 {
            writer.send(&ServerMessage::Output { session_id: "s_behind".into(), bytes: format!("line {index}\n").into_bytes() });
        }
        assert!(writer.is_gone(), "the control failed: a terminal past its bound was kept");
        let mut last = None;
        for line in BufReader::new(theirs).lines() {
            let Ok(line) = line else { break };
            last = serde_json::from_str::<serde_json::Value>(&line).ok();
        }
        let last = last.unwrap_or_default();
        let reason = last["reason"].as_str().unwrap_or_default().to_string();
        assert_eq!(last["type"].as_str(), Some("closed"), "a terminal dropped for falling behind got no closing frame; its last frame was {last}");
        assert!(reason.contains("fell behind") && reason.contains("resolute attach s_behind"), "the closing frame does not say the terminal fell behind and how to attach again: {reason}");
        let logged = std::fs::read_to_string(crate::storage::Layout::at(&home).daemon_log()).unwrap_or_default();
        assert!(logged.contains("s_behind") && logged.contains("client 7") && logged.contains("fell behind"), "the daemon log does not name the session and client that fell behind:\n{logged}");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_client_that_stops_reading_is_written_to_under_a_deadline() {
        let (ours, theirs) = UnixStream::pair().expect("a socket pair");
        let writer = Writer::new(ours);
        assert!(
            !writer.is_gone(),
            "a fresh socket was taken for one that has gone"
        );
        let held = writer.stream.lock().unwrap_or_else(|e| e.into_inner());
        let set = held
            .write_timeout()
            .expect("the socket reports its write timeout");
        drop(held);
        assert_eq!(
            set,
            Some(WRITE_TIMEOUT),
            "a write to a client has no deadline, so a client that stops reading \
             holds whatever the sender is holding for as long as it likes"
        );
        drop(theirs);
    }

    #[test]
    fn a_client_whose_reader_has_gone_stops_being_written_to() {
        let (ours, theirs) = UnixStream::pair().expect("a socket pair");
        let writer = Writer::new(ours);
        drop(theirs);

        for _ in 0..64 {
            writer.send(&ServerMessage::State {
                session_id: "s_1".to_string(),
                state: "running".to_string(),
            });
            if writer.is_gone() {
                break;
            }
        }
        assert!(
            writer.is_gone(),
            "the reader is gone and the writer still reports the client is there, \
             so every later frame is written to a socket nobody reads"
        );
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn paged_event_reads_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"", |path| {
            events_for_a_page(path, 0).map(|_| ()).map_err(|why| why.to_string())
        });
    }
}

#[cfg(test)]
mod refusal_repair_gate {
    use super::*;

    #[test]
    fn does_an_unreadable_configuration_reply_name_the_host_operator() {
        let said = configuration_refusal("probe.toml could not be read (permission denied)");
        assert!(said.contains("probe.toml") && said.contains("operator") && said.contains("daemon host") && said.contains("resolute config check"), "{said}");
        assert!(!said.contains("schedule.max_model_events"));
    }

}

#[cfg(test)]
mod terminal_sink_tests {
    use super::*;

    #[test]
    fn an_ignored_field_wrapper_keeps_the_reported_terminal() {
        let (ours, _peer) = UnixStream::pair().unwrap();
        let writer = Arc::new(Writer::new(ours));
        for terminal in [false, true] {
            writer.terminal.store(terminal, std::sync::atomic::Ordering::SeqCst);
            let sink = writer.clone() as Arc<dyn Sink>;
            let wrapped = naming_what_it_ignored(&sink, r#"{"type":"session.attach","session_id":"s_terminal","extra":true}"#);
            assert_eq!(wrapped.tty().is_interactive(), terminal);
        }
    }
}
