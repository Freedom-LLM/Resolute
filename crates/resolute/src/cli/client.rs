use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::daemon::protocol::{Answer, ClientMessage, ServerMessage, View, encode};

pub const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

pub fn how_to_start_the_daemon() -> String {
    let layout = match crate::storage::Layout::held_by_this_process().map(Ok).unwrap_or_else(crate::storage::Layout::try_of_this_operator) {
        Ok(layout) => layout,
        Err(why) => return why,
    };
    let unit = crate::setup::systemd::unit_name_for(&layout);
    let installed = crate::setup::systemd::user_unit_dir().ok()
        .into_iter()
        .chain([
            std::path::PathBuf::from("/etc/systemd/user"),
            std::path::PathBuf::from("/usr/lib/systemd/user"),
        ])
        .any(|dir| dir.join(format!("{unit}.service")).is_file());
    match installed {
        true => format!(
            "Daemon not running. `resolute run` starts it in the background by itself. To \
             start it on its own, use `systemctl --user start {unit}`, or run `resolute \
             daemon start` in a second terminal: it runs in the foreground and holds the \
             terminal it is started in."
        ),
        false => "Daemon not running. `resolute run` starts it in the background by itself. To \
                  start it on its own, run `resolute daemon start` in a second terminal: it runs \
                  in the foreground and holds the terminal it is started in. `resolute setup` \
                  can install it to start at login instead."
            .to_string(),
    }
}

#[derive(Debug)]
pub struct Client {
    stream: Mutex<UnixStream>,
    path: std::path::PathBuf,
    ahead: Mutex<Vec<u8>>,
    reason: Mutex<Option<String>>,
}

impl Client {
    pub fn the_daemon_refused_this_connection(&self) -> bool {
        self.reason.lock().unwrap_or_else(|e| e.into_inner()).as_deref() == Some(crate::daemon::protocol::REFUSED_CONNECTION)
    }

    pub fn connect(socket_path: &std::path::Path) -> Result<Client, String> {
        Client::connect_if_running(socket_path)?.ok_or_else(|| {
            match crate::daemon::pidfile::daemon_at(&socket_path.with_file_name(crate::storage::PID_FILE)) {
                crate::daemon::pidfile::Daemon::Live(pid) => format!(
                    "The daemon (pid {pid}) is running and its socket {} takes no connection yet, so \
                     nothing was sent. `resolute daemon status` says how it is.",
                    socket_path.display()
                ),
                _ => how_to_start_the_daemon(),
            }
        })
    }

    pub fn connect_if_running(socket_path: &std::path::Path) -> Result<Option<Client>, String> {
        match UnixStream::connect(socket_path) {
            Ok(stream) => Ok(Some(Client {
                stream: Mutex::new(stream),
                ahead: Mutex::new(Vec::new()), reason: Mutex::new(None),
                path: socket_path.to_path_buf(),
            })),
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                ) =>
            {
                Ok(None)
            }
            Err(err) => Err(format!(
                "The daemon's socket {} is there and this connection to it failed: {err}. \
                 Starting another daemon will not help; check the socket's owner and \
                 permissions, and `resolute daemon status`.",
                socket_path.display()
            )),
        }
    }

    pub fn check_version(&self, expected: &str) -> Result<(), String> {
        let running = self.request(
            &ClientMessage::Version,
            |frame| match frame {
                ServerMessage::Reply { data } => Some(Ok(data
                    .get("version")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown")
                    .to_string())),
                _ => None,
            },
        )?;
        if running == expected {
            return Ok(());
        }
        Err(format!(
            "The running daemon is version {running}; this CLI is {expected}. They would \
             disagree about behavior you are about to rely on.\n  \
             Restart it:  resolute daemon stop && resolute daemon start"
        ))
    }

    pub fn ask_what_the_daemon_is_doing(&self) -> Result<serde_json::Value, String> {
        self.request(&ClientMessage::DaemonStatus, |frame| match frame {
            ServerMessage::Reply { data } => Some(Ok(data.clone())),
            _ => None,
        })
    }

    pub fn socket_path(&self) -> &std::path::Path {
        &self.path
    }

    pub fn send(&self, message: &ClientMessage) -> Result<(), String> {
        let mut value = message.to_json();
        if matches!(message, ClientMessage::SessionStart { .. } | ClientMessage::SessionAttach { .. }) {
            use std::os::fd::AsRawFd;
            let terminal = crate::cli::ui::term::Tty::of_fd(std::io::stdout().as_raw_fd()).is_interactive();
            value["terminal"] = serde_json::Value::Bool(terminal);
        }
        let line = encode(&value);
        let mut stream = self.stream.lock().unwrap_or_else(|e| e.into_inner());
        stream
            .write_all(line.as_bytes())
            .and_then(|()| stream.flush())
            .map_err(|e| format!("The daemon connection failed: {e}"))
    }

    fn try_clone(&self) -> Result<UnixStream, String> {
        self.stream
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .try_clone()
            .map_err(|e| format!("cannot split the daemon connection: {e}"))
    }

    pub fn request<T, F>(&self, message: &ClientMessage, done: F) -> Result<T, String>
    where
        F: Fn(&ServerMessage) -> Option<Result<T, String>>,
    {
        self.send(message)?;
        let socket = self.try_clone()?;
        if socket.read_timeout().ok().flatten().is_none() {
            let _ = socket.set_read_timeout(Some(REQUEST_TIMEOUT));
        }
        let bound = socket
            .read_timeout()
            .ok()
            .flatten()
            .unwrap_or(REQUEST_TIMEOUT);
        let mut reader = BufReader::new(std::io::Cursor::new(self.take_ahead()).chain(socket));
        let answered = loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) => break Err("The daemon closed the connection without answering.".to_string()),
                Ok(_) => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    break Err(format!(
                        "The daemon accepted the connection but did not answer within \
                         {}s. Check it with `resolute daemon status`.",
                        bound.as_secs()
                    ));
                }
                Err(_) => break Err("The daemon closed the connection without answering.".to_string()),
            }
            if line.trim().is_empty() {
                continue;
            }
            let frame = match ServerMessage::parse(line.trim_end_matches(['\n', '\r'])) {
                Ok(frame) => frame,
                Err(err) => break Err(a_frame_this_build_cannot_read(line.trim_end_matches(['\n', '\r']), &err.to_string())),
            };
            if let ServerMessage::Notice { message } | ServerMessage::SessionNotice { message, .. } = &frame {
                eprintln!("{message}");
                continue;
            }
            if let ServerMessage::Error { message } = &frame {
                *self.reason.lock().unwrap_or_else(|e| e.into_inner()) = crate::daemon::protocol::the_reason_on(line.trim_end_matches(['\n', '\r']));
                break Err(message.clone());
            }
            if let Some(outcome) = done(&frame) {
                break outcome;
            }
        };
        self.keep_ahead(reader);
        answered
    }

    pub(crate) fn take_ahead(&self) -> Vec<u8> {
        std::mem::take(&mut *self.ahead.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn keep_ahead(&self, reader: BufReader<std::io::Chain<std::io::Cursor<Vec<u8>>, UnixStream>>) {
        let mut kept = reader.buffer().to_vec();
        let (unread, _) = reader.into_inner().into_inner();
        let at = usize::try_from(unread.position()).unwrap_or(usize::MAX).min(unread.get_ref().len());
        kept.extend_from_slice(&unread.get_ref()[at..]);
        *self.ahead.lock().unwrap_or_else(|e| e.into_inner()) = kept;
    }
}

#[derive(Default)]
struct Outstanding {
    call_id: Option<String>,
    answered: std::collections::HashSet<String>,
    details: Vec<String>,
    waiver_tool: Option<String>,
    confirm: bool,
    safety: bool,
    typed: String,
    waiting: std::collections::VecDeque<Waiting>,
    asked_at: Option<std::time::Instant>,
}

#[derive(Default)]
struct Waiting {
    call_id: String,
    details: Vec<String>,
    waiver_tool: Option<String>,
    confirm: bool,
    safety: bool,
}

impl Outstanding {
    fn take_up_the_next_question(&mut self) {
        if self.call_id.is_some() {
            return;
        }
        while let Some(next) = self.waiting.pop_front() {
            if self.answered.contains(&next.call_id) {
                continue;
            }
            self.call_id = Some(next.call_id);
            self.asked_at = Some(std::time::Instant::now());
            self.details = next.details;
            self.waiver_tool = next.waiver_tool;
            self.confirm = next.confirm;
            self.safety = next.safety;
            self.typed.clear();
            return;
        }
    }

    fn every_open_question(&mut self) -> Vec<String> {
        let mut open: Vec<String> = self.call_id.take().into_iter().collect();
        open.extend(self.waiting.drain(..).map(|waiting| waiting.call_id));
        open.retain(|call_id| self.answered.insert(call_id.clone()));
        open
    }
}

pub const SIZE_POLL: std::time::Duration = std::time::Duration::from_millis(250);

fn a_frame_this_build_cannot_read(line: &str, why: &str) -> String {
    let shown: String = line.chars().take(160).collect();
    format!(
        "A message from the daemon could not be read by this resolute ({why}): {shown}. The daemon \
         and this CLI are probably different versions; restart it with `resolute daemon stop && \
         resolute daemon start`."
    )
}

fn looks_like_a_question(line: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(line)
        .ok()
        .and_then(|frame| frame.get("type").and_then(serde_json::Value::as_str).map(str::to_string))
        .is_some_and(|kind| kind.split(['_', '.', '-']).any(|segment| ["perm", "question", "ask", "approv"].iter().any(|stem| segment.starts_with(stem))))
}

#[derive(Debug)]
pub struct Closing {
    pub reason: String,
    pub state: Option<crate::session::state::State>,
}

impl Closing {
    pub fn terminal_exit(&self) -> std::process::ExitCode {
        if self.reason == crate::daemon::registry::NO_MODEL_CONFIGURED {
            return crate::cli::Exit::Config.into();
        }
        match self.state {
            Some(crate::session::state::State::Failed | crate::session::state::State::Killed) => {
                crate::cli::Exit::General.into()
            }
            None => crate::cli::Exit::General.into(),
            Some(crate::session::state::State::Detached) if !self.left_by_this_terminal() => {
                crate::cli::Exit::General.into()
            }
            _ => std::process::ExitCode::SUCCESS,
        }
    }

    pub fn left_by_this_terminal(&self) -> bool {
        self.reason == "session detached" || self.reason == "client disconnected"
    }
}

struct Watched<'a, W: Write> {
    screen: &'a mut W,
    paste_on: bool,
    plain_input: bool,
    stripper: Option<crate::cli::ui::palette::ColorStripper>,
    to_a_terminal: bool,
}

impl<W: Write> Write for Watched<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let on = crate::cli::ui::term::ansi::BRACKETED_PASTE_ON.as_bytes();
        let off = crate::cli::ui::term::ansi::BRACKETED_PASTE_OFF.as_bytes();
        match (bytes.windows(on.len()).rposition(|w| w == on), bytes.windows(off.len()).rposition(|w| w == off)) {
            (Some(at_on), Some(at_off)) => self.paste_on = at_on > at_off,
            (Some(_), None) => self.paste_on = true,
            (None, Some(_)) => self.paste_on = false,
            (None, None) => {}
        }
        if let Some(stripper) = self.stripper.as_mut() {
            let plain = stripper.pass(bytes);
            if self.to_a_terminal {
                self.screen.write_all(&plain)?;
                return Ok(bytes.len());
            }
            let text = crate::cli::ui::palette::strip_ansi(&String::from_utf8_lossy(&plain));
            let text = if self.plain_input { text.replace('\r', "") } else { text };
            self.screen.write_all(text.as_bytes())?;
            return Ok(bytes.len());
        }
        if self.plain_input {
            let plain: Vec<u8> = bytes.iter().copied().filter(|byte| *byte != b'\r').collect();
            self.screen.write_all(&plain)?;
            return Ok(bytes.len());
        }
        self.screen.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.screen.flush()
    }
}

pub fn attach<R: Read + Send + 'static, W: Write>(
    client: Arc<Client>,
    session_id: &str,
    keyboard: (R, bool),
    screen: &mut W,
    size: (u16, u16),
    answers_on_stdin: bool,
) -> Result<Closing, String> {
    attach_rendered(client, session_id, keyboard, screen, size, answers_on_stdin, crate::cli::ui::Paint::from_no_color(false), false, false, Vec::new())
}

#[allow(clippy::too_many_arguments)]
pub fn attach_with_paint<R: Read + Send + 'static, W: Write>(
    client: Arc<Client>,
    session_id: &str,
    keyboard: (R, bool),
    screen: &mut W,
    size: (u16, u16),
    answers_on_stdin: bool,
    paint: crate::cli::ui::Paint,
    first_turn_pending: bool,
    shown_before_the_attach: Vec<u8>,
) -> Result<Closing, String> {
    attach_rendered(client, session_id, keyboard, screen, size, answers_on_stdin, paint, true, first_turn_pending, shown_before_the_attach)
}

#[allow(clippy::too_many_arguments)]
fn attach_rendered<R: Read + Send + 'static, W: Write>(
    client: Arc<Client>,
    session_id: &str,
    keyboard: (R, bool),
    screen: &mut W,
    size: (u16, u16),
    answers_on_stdin: bool,
    paint: crate::cli::ui::Paint,
    starts_the_session: bool,
    first_turn_pending: bool,
    shown_before_the_attach: Vec<u8>,
) -> Result<Closing, String> {
    let mut watched = Watched { screen, paste_on: false, plain_input: !keyboard.1, stripper: (paint == crate::cli::ui::Paint::Off || !crate::cli::ui::term::Tty::of_fd(libc::STDOUT_FILENO).is_interactive()).then(crate::cli::ui::palette::ColorStripper::default), to_a_terminal: crate::cli::ui::term::Tty::of_fd(libc::STDOUT_FILENO).is_interactive() };
    let ended = attach_watched(client, session_id, keyboard, &mut watched, size, Viewing::Rendered, answers_on_stdin, paint, starts_the_session, first_turn_pending, shown_before_the_attach);
    if watched.paste_on {
        let _ = watched.write_all(crate::cli::ui::term::ansi::BRACKETED_PASTE_OFF.as_bytes());
        let _ = watched.screen.flush();
    }
    ended
}

pub type History = Box<dyn FnOnce() -> Result<Vec<serde_json::Value>, String> + Send>;

fn not_yet_shown(seq: Option<u64>, shown: Option<u64>) -> bool {
    !seq.is_some_and(|seq| shown.is_some_and(|last| seq <= last))
}

pub enum Viewing {
    Rendered,
    Events(History),
}

#[allow(clippy::too_many_arguments)]
pub fn attach_to_the_event_stream<R: Read + Send + 'static, W: Write>(
    client: Arc<Client>,
    session_id: &str,
    keyboard: (R, bool),
    out: &mut W,
    history: History,
    answers_on_stdin: bool,
    paint: crate::cli::ui::Paint,
    first_turn_pending: bool,
) -> Result<Closing, String> {
    attach_watched(client, session_id, keyboard, out, (80, 24), Viewing::Events(history), answers_on_stdin, paint, true, first_turn_pending, Vec::new())
}

#[allow(clippy::too_many_arguments)]
fn attach_watched<R: Read + Send + 'static, W: Write>(
    client: Arc<Client>,
    session_id: &str,
    (mut keyboard, typed): (R, bool),
    screen: &mut W,
    size: (u16, u16),
    viewing: Viewing,
    answers_on_stdin: bool,
    paint: crate::cli::ui::Paint,
    starts_the_session: bool,
    first_turn_pending: bool,
    shown_before_the_attach: Vec<u8>,
) -> Result<Closing, String> {
    let (streaming, mut history) = match viewing {
        Viewing::Rendered => (false, None),
        Viewing::Events(history) => (true, Some(history)),
    };
    let mut shown: Option<u64> = None;
    let aside = |screen: &mut W, text: &[u8]| {
        if streaming {
            let mut err = std::io::stderr();
            let _ = err.write_all(text);
            let _ = err.flush();
        } else {
            let _ = screen.write_all(text);
            let _ = screen.flush();
        }
    };
    client.send(&ClientMessage::SessionAttach {
        session_id: session_id.to_string(),
        view: match streaming {
            true => View::Events,
            false => View::Rendered,
        },
        cols: size.0,
        rows: size.1,
    })?;

    let outstanding = Arc::new(Mutex::new(Outstanding::default()));
    let running = Arc::new(AtomicBool::new(true));

    let leaving = Arc::new(Leaving::default());
    leaving.keys_are_typed.store(typed, Ordering::SeqCst);
    let keys_client = Arc::clone(&client);
    let keys_id = session_id.to_string();
    let keys_pending = Arc::clone(&outstanding);
    let keys_running = Arc::clone(&running);
    let keys_leaving = Arc::clone(&leaving);
    std::thread::spawn(move || {
        let mut buf = [0u8; 1024];
        let mut buffered = Vec::new();
        let mut held_back = Vec::new();
        let mut pasting = false;
        let before_the_first_turn = |leaving: &Leaving| first_turn_pending && !leaving.first_turn_started.load(Ordering::SeqCst);
        while keys_running.load(Ordering::SeqCst) {
            let mut read = if buffered.is_empty() { keyboard.read(&mut buf).unwrap_or(0) } else {
                let read = buffered.len().min(buf.len());
                buf[..read].copy_from_slice(&buffered[..read]);
                buffered.drain(..read);
                read
            };
            if !typed && let Some(end) = buf[..read].iter().position(|byte| matches!(byte, b'\n' | b'\r')) {
                let end = end + 1;
                buffered.splice(0..0, buf[end..read].iter().copied());
                read = end;
            }
            if read == 0 {
                keys_leaving.keyboard_gone.store(true, Ordering::SeqCst);
                if !typed {
                    let mut held = keys_pending.lock().unwrap_or_else(|e| e.into_inner());
                    if held.confirm && !held.typed.is_empty() && let Some(call_id) = held.call_id.clone() {
                        let line = std::mem::take(&mut held.typed);
                        let decided = typed_back(&mut held, call_id, line);
                        let _ = keys_leaving.send_the_decision(&keys_client, &keys_id, decided.into_the_decision(&keys_id));
                    }
                }
                let pending = keys_pending.lock().unwrap_or_else(|e| e.into_inner()).every_open_question();
                if !typed && answers_on_stdin {
                    for call_id in pending {
                        let _ = keys_leaving.send_the_decision(&keys_client, &keys_id, the_decision(&keys_id, &call_id, Answer::Deny, None));
                    }
                }
                if !held_back.is_empty() {
                    let _ = keys_leaving.send_keys(&keys_client, &keys_id, std::mem::take(&mut held_back));
                }
                keys_leaving.leave_once_idle(&keys_client, &keys_id);
                break;
            }
            let bytes = &buf[..read];
            if bytes == b"\x03" {
                if keys_leaving.send_keys(&keys_client, &keys_id, bytes.to_vec()).is_err() { break; }
                continue;
            }

            if !typed {
                keys_leaving.ask_for_status(&keys_client, &keys_id);
                while keys_running.load(Ordering::SeqCst)
                    && {
                        let mut held = keys_pending.lock().unwrap_or_else(|e| e.into_inner());
                        held.take_up_the_next_question();
                        held.call_id.is_none()
                    }
                {
                    if before_the_first_turn(&keys_leaving) {
                        if keys_leaving.asking.swap(false, Ordering::SeqCst) {
                            break;
                        }
                    } else if keys_leaving.ready_for_a_line() {
                        keys_leaving.asking.store(false, Ordering::SeqCst);
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            let in_a_paste = pasting || a_paste_opens(bytes);
            pasting = still_pasting(pasting, bytes);
            let (pending, confirm) = {
                let mut held = keys_pending.lock().unwrap_or_else(|e| e.into_inner());
                held.take_up_the_next_question();
                let drawn_just_now = held.asked_at.is_some_and(|asked| asked.elapsed() < crate::cli::ui::screen::ANSWER_ARMING);
                (held.call_id.clone().filter(|_| !(typed && (in_a_paste || drawn_just_now))), held.confirm)
            };
            if let Some(call_id) = pending {
                if !typed && !answers_on_stdin {
                    held_back.extend_from_slice(bytes);
                    continue;
                }
                if confirm {
                    let mut held = keys_pending.lock().unwrap_or_else(|e| e.into_inner());
                    let bytes = if held.typed.is_empty() && bytes.first() == Some(&b'd') {
                        let _ = writeln!(std::io::stderr(), "{}", held.details.join("\n"));
                        &bytes[1..]
                    } else { bytes };
                    match typed_so_far(&mut held.typed, bytes) {
                        Typing::More => continue,
                        Typing::Abandoned => {
                            held.typed.clear();
                            held.call_id = None;
                            held.answered.insert(call_id.clone());
                            let _ = keys_leaving.send_the_decision(&keys_client, &keys_id, the_decision(&keys_id, &call_id, Answer::Deny, None));
                            continue;
                        }
                        Typing::Done(line) => {
                            let decided = typed_back(&mut held, call_id, line);
                            let _ = keys_leaving.send_the_decision(&keys_client, &keys_id, decided.into_the_decision(&keys_id));
                            continue;
                        }
                    }
                }
                if !typed {
                    let (line, rest) = {
                        let mut held = keys_pending.lock().unwrap_or_else(|e| e.into_inner());
                        held.typed.push_str(&String::from_utf8_lossy(bytes));
                        let Some(end) = held.typed.find(['\n', '\r']) else {
                            continue;
                        };
                        let line = held.typed[..end].to_string();
                        let rest = held.typed[end + 1..].to_string();
                        held.typed.clear();
                        (line, rest)
                    };
                    if line.trim() == "d" {
                        let held = keys_pending.lock().unwrap_or_else(|e| e.into_inner());
                        if !held.details.is_empty() {
                            let _ = writeln!(std::io::stderr(), "{}", held.details.join("\n"));
                            drop(held);
                            buffered.extend_from_slice(rest.as_bytes());
                            continue;
                        }
                    }
                    let answered = Answer::parse(line.trim()).or_else(|| line.trim().is_empty().then_some(Answer::Deny));
                    let forward = match answered.filter(|_| answers_on_stdin) {
                        Some(answer) => {
                            let mut held = keys_pending.lock().unwrap_or_else(|e| e.into_inner());
                            held.call_id = None;
                            held.answered.insert(call_id.clone());
                            drop(held);
                            let _ = keys_leaving.send_the_decision(&keys_client, &keys_id, the_decision(&keys_id, &call_id, answer, None));
                            buffered.extend_from_slice(rest.as_bytes());
                            String::new()
                        }
                        None => format!("{line}\n{rest}"),
                    };
                    if !forward.is_empty() && keys_leaving.send_keys(&keys_client, &keys_id, forward.into_bytes()).is_err() {
                        break;
                    }
                    continue;
                }
                if bytes == b"d" {
                    let held = keys_pending.lock().unwrap_or_else(|e| e.into_inner());
                    if !held.details.is_empty() {
                        let _ = write!(std::io::stderr(), "\r\n{}\r\n", held.details.join("\r\n"));
                        continue;
                    }
                }
                if let Some(answer) = decision_key(bytes) {
                    let mut held = keys_pending.lock().unwrap_or_else(|e| e.into_inner());
                    held.call_id = None;
                    held.answered.insert(call_id.clone());
                    drop(held);
                    let _ = keys_leaving.send_the_decision(&keys_client, &keys_id, the_decision(&keys_id, &call_id, answer, None));
                    continue;
                }
            }
            let bytes = match held_back.is_empty() {
                true => bytes.to_vec(),
                false => {
                    held_back.extend_from_slice(bytes);
                    std::mem::take(&mut held_back)
                }
            };
            if keys_leaving.send_keys(&keys_client, &keys_id, bytes).is_err() {
                break;
            }
        }
    });

    let terminal = crate::cli::ui::term::Size::current();
    let watching = (terminal.width as u16, terminal.height as u16) == size;
    let size_client = Arc::clone(&client);
    let size_id = session_id.to_string();
    let size_running = Arc::clone(&running);
    let interrupt = ((!typed && starts_the_session) || (typed && crate::cli::ui::term::Tty::of_fd(libc::STDIN_FILENO).is_interactive()))
        .then(|| Arc::new(crate::cli::interrupt::stops_the_turn(Arc::new(AtomicBool::new(false)))));
    std::thread::spawn(move || {
        let mut held = size;
        while size_running.load(Ordering::SeqCst) {
            std::thread::sleep(SIZE_POLL);
            if !watching { continue; }
            let now = crate::cli::ui::term::Size::current();
            let now = (now.width as u16, now.height as u16);
            if now == held {
                continue;
            }
            held = now;
            if size_client
                .send(&ClientMessage::Resize {
                    session_id: size_id.clone(),
                    cols: now.0,
                    rows: now.1,
                })
                .is_err()
            {
                break;
            }
        }
    });

    let (mut reader, socket) = match client.try_clone().and_then(|held| {
        held.set_read_timeout(None)
            .map(|()| held)
            .map_err(|e| format!("cannot wait on the daemon connection for as long as the session runs: {e}"))
    }) {
        Ok(held) => {
            let socket = std::os::fd::AsRawFd::as_raw_fd(&held);
            (BufReader::new(std::io::Cursor::new(client.take_ahead()).chain(held)), socket)
        }
        Err(err) => {
            running.store(false, Ordering::SeqCst);
            return Err(err);
        }
    };
    let mut told_of_an_unreadable_frame = false;
    let mut ended = Closing {
        reason: format!(
            "the daemon closed the connection. If this terminal was suspended or slow to read, it was let go for \
             falling behind; `resolute attach {session_id}` rejoins the session."
        ),
        state: None,
    };
    let mut attached = false;
    let mut colors = (paint == crate::cli::ui::Paint::Off)
        .then(crate::cli::ui::palette::ColorStripper::default);
    if !streaming && !shown_before_the_attach.is_empty() {
        let bytes = match colors.as_mut() {
            Some(stripper) => stripper.pass(&shown_before_the_attach),
            None => shown_before_the_attach,
        };
        let _ = screen.write_all(&bytes);
        let _ = screen.flush();
    }
    let mut interrupted = false;
    let mut arrived = String::new();
    loop {
        if !interrupted
            && let Some(wakes) = interrupt.as_ref().and_then(|interrupt| interrupt.wakes())
            && nothing_read_ahead(&reader)
            && pressed_before_the_next_frame(socket, wakes)
        {
            interrupted = true;
            let _ = leaving.send_keys(&client, session_id, vec![3]);
            if !typed {
                eprintln!("Interrupted. Session `{session_id}` stays in the daemon, and this terminal leaves once it settles. `resolute attach {session_id}` rejoins it.");
                leaving.leave_once_idle(&client, session_id);
            }
            continue;
        }
        arrived.clear();
        if !matches!(reader.read_line(&mut arrived), Ok(read) if read > 0) {
            break;
        }
        let line = arrived.strip_suffix('\n').unwrap_or(&arrived);
        let line = line.strip_suffix('\r').unwrap_or(line).to_string();
        if line.trim().is_empty() {
            continue;
        }
        let frame = match ServerMessage::parse(&line) {
            Ok(frame) => frame,
            Err(err) => {
                let said = a_frame_this_build_cannot_read(&line, &err.to_string());
                if looks_like_a_question(&line) {
                    running.store(false, Ordering::SeqCst);
                    return Err(format!("{said} It looks like a question, so this terminal stops here rather than go on as if nothing was asked."));
                }
                if !told_of_an_unreadable_frame {
                    eprintln!("{said}");
                    told_of_an_unreadable_frame = true;
                }
                continue;
            }
        };
        let terminal_preamble = matches!(&frame, ServerMessage::TerminalPreamble { .. });
        match frame {
            ServerMessage::Output { bytes, .. } | ServerMessage::TerminalPreamble { bytes, .. } => {
                if streaming || (terminal_preamble && !crate::cli::ui::term::Tty::of_fd(libc::STDOUT_FILENO).is_interactive()) {
                    continue;
                }
                let bytes = match colors.as_mut() {
                    Some(stripper) => stripper.pass(&bytes),
                    None => bytes,
                };
                let _ = screen.write_all(&bytes);
                let _ = screen.flush();
            }
            ServerMessage::Event { event, .. } => {
                let seq = event.get("seq").and_then(serde_json::Value::as_u64);
                if streaming && not_yet_shown(seq, shown) {
                    let _ = writeln!(screen, "{event}");
                    let _ = screen.flush();
                    shown = seq.or(shown);
                }
            }
            ServerMessage::PermRequest {
                session_id: asking,
                call_id,
                tool,
                summary,
                grant_scope,
                folder_scope,
                facts,
                details,
                kind,
                heading,
                confirm,
                needs_user_password,
                whole,
                ..
            } => {
                let a_child_asks = asking != session_id;
                if a_child_asks && typed {
                    continue;
                }
                let call_id = held_call(&asking, &call_id);
                let waiver = kind == crate::cli::ui::permission::WAIVER_KIND;
                let safety = needs_user_password;
                let waiver_tool = waiver.then(|| tool.clone());
                let asked = the_question(
                    match waiver {
                        true => crate::cli::ui::permission::Prompt::ConfinementWaiver { tool, summary },
                        false => crate::cli::ui::permission::Prompt::Relayed {
                            facts: facts.clone(),
                            grant_scope,
                            folder_scope,
                            details: details.clone(),
                            heading,
                            kind: kind.clone(),
                        },
                    },
                    &facts,
                    confirm,
                    needs_user_password,
                    size.0 as usize,
                );
                let asked = if confirm { format!("{asked}\r\nRuns: {}\r\n", crate::daemon::perm::shown_whole(&whole).0) } else { asked };
                let asked = match colors.as_mut() {
                    Some(stripper) => stripper.pass(asked.as_bytes()),
                    None => asked.into_bytes(),
                };
                if !a_child_asks {
                    aside(screen, &asked);
                }
                if !typed && !answers_on_stdin {
                    aside(screen, format!("{}\r\n", crate::cli::ui::screen::NOT_ASKED_OF_A_PIPE).as_bytes());
                }
                if !typed || leaving.keyboard_gone.load(Ordering::SeqCst) {
                    leaving.something_changed(&client, session_id);
                }
                let mut held = outstanding.lock().unwrap_or_else(|e| e.into_inner());
                if held.answered.contains(&call_id) { continue; }
                if !typed && answers_on_stdin && leaving.keyboard_gone.load(Ordering::SeqCst) {
                    held.answered.insert(call_id.clone());
                    let _ = leaving.send_the_decision(&client, session_id, the_decision(session_id, &call_id, Answer::Deny, None));
                    continue;
                }
                let asked = Waiting { call_id: call_id.clone(), details, waiver_tool, confirm: confirm || waiver || safety, safety };
                match held.call_id.as_ref() {
                    Some(open) if *open != call_id => {
                        if !held.waiting.iter().any(|waiting| waiting.call_id == call_id) {
                            held.waiting.push_back(asked);
                        }
                    }
                    _ => {
                        held.call_id = Some(asked.call_id);
                        held.asked_at = Some(std::time::Instant::now());
                        held.confirm = asked.confirm;
                        held.safety = asked.safety;
                        held.details = asked.details;
                        held.waiver_tool = asked.waiver_tool;
                        held.typed.clear();
                    }
                }
            }
            ServerMessage::PermResolved { session_id: asking, call_id, .. } => {
                let call_id = held_call(&asking, &call_id);
                let mut held = outstanding.lock().unwrap_or_else(|e| e.into_inner());
                held.answered.remove(&call_id);
                held.waiting.retain(|waiting| waiting.call_id != call_id);
                if held.call_id.as_ref().is_some_and(|open| *open != call_id) {
                    continue;
                }
                held.call_id = None;
                held.confirm = false;
                held.safety = false;
                held.typed.clear();
            }
            ServerMessage::Attached { role, .. } => {
                if role == crate::daemon::protocol::Role::Interactive && !streaming {
                    let current = crate::cli::ui::term::Size::current();
                    let _ = client.send(&ClientMessage::Resize {
                        session_id: session_id.to_string(),
                        cols: current.width as u16,
                        rows: current.height as u16,
                    });
                }
                attached = true;
                if !typed || leaving.keyboard_gone.load(Ordering::SeqCst) {
                    leaving.something_changed(&client, session_id);
                }
                if role == crate::daemon::protocol::Role::ReadOnly {
                    aside(screen, read_only_notice().as_bytes());
                }
                if let Some(fetch) = history.take() {
                    match fetch() {
                        Ok(events) => {
                            for event in events {
                                let _ = writeln!(screen, "{event}");
                                shown = event.get("seq").and_then(serde_json::Value::as_u64).or(shown);
                            }
                            let _ = screen.flush();
                        }
                        Err(why) => {
                            running.store(false, Ordering::SeqCst);
                            return Err(why);
                        }
                    }
                }
            }
            ServerMessage::Closed { reason, state, .. } => {
                ended = Closing {
                    reason,
                    state: crate::session::state::State::parse(&state),
                };
                break;
            }
            ServerMessage::Changed { session_id: changed } if changed == session_id => {
                if !typed || leaving.keyboard_gone.load(Ordering::SeqCst) {
                    leaving.something_changed(&client, &changed);
                }
            }
            ServerMessage::Reply { data } if data.get("session_id").and_then(serde_json::Value::as_str) == Some(session_id) => {
                leaving.heard_status(&data);
                leaving.leave_if_idle(&client, session_id);
            }
            ServerMessage::State { state, .. } => {
                if state == crate::session::state::State::Running.as_str() {
                    leaving.first_turn_started.store(true, Ordering::SeqCst);
                }
                if (!typed || leaving.keyboard_gone.load(Ordering::SeqCst))
                    && !crate::session::state::State::parse(&state).is_some_and(|state| state.is_terminal())
                {
                    leaving.something_changed(&client, session_id);
                }
            }
            ServerMessage::Notice { message } | ServerMessage::SessionNotice { message, .. } => {
                aside(screen, format!("\r\n  {message}\r\n").as_bytes());
            }
            ServerMessage::Said { text, .. } if streaming => {
                aside(screen, format!("{text}\n").as_bytes());
            }
            ServerMessage::Error { message } => {
                let answering = outstanding
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .call_id
                    .is_some();
                if answering {
                    aside(screen, format!("\r\n  {message}\r\n").as_bytes());
                    continue;
                }
                running.store(false, Ordering::SeqCst);
                return Err(message);
            }
            _ => {}
        }
    }
    running.store(false, Ordering::SeqCst);
    if !attached {
        return Err(format!(
            "The daemon closed the connection without attaching to {session_id}. \
             It did not say why. Run `resolute sessions` to see whether that \
             session is still running."
        ));
    }
    Ok(ended)
}

type FromTheDaemon = BufReader<std::io::Chain<std::io::Cursor<Vec<u8>>, UnixStream>>;

fn nothing_read_ahead(reader: &FromTheDaemon) -> bool {
    let (ahead, _) = reader.get_ref().get_ref();
    reader.buffer().is_empty() && ahead.position() >= ahead.get_ref().len() as u64
}

fn pressed_before_the_next_frame(socket: std::os::fd::RawFd, wakes: std::os::fd::BorrowedFd<'_>) -> bool {
    let mut watched = [
        libc::pollfd { fd: socket, events: libc::POLLIN, revents: 0 },
        libc::pollfd { fd: std::os::fd::AsRawFd::as_raw_fd(&wakes), events: libc::POLLIN, revents: 0 },
    ];
    loop {
        // SAFETY: poll reads and writes only this local array of two pollfd records for the duration of the call.
        let ready = unsafe { libc::poll(watched.as_mut_ptr(), watched.len() as libc::nfds_t, -1) };
        if ready >= 0 || std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            break;
        }
    }
    watched[1].revents & libc::POLLIN != 0
}

#[derive(Clone, Copy, Default)]
struct Verdict {
    heard: u64,
    ready_after: u64,
    idle_after: u64,
}

#[derive(Default)]
struct Leaving {
    keyboard_gone: AtomicBool,
    keys_are_typed: AtomicBool,
    asking: AtomicBool,
    first_turn_started: AtomicBool,
    sent: AtomicBool,
    keys_sent: std::sync::atomic::AtomicU64,
    verdict: Mutex<Verdict>,
    status_asked: std::sync::atomic::AtomicU64,
    status_heard: std::sync::atomic::AtomicU64,
    heed_from: std::sync::atomic::AtomicU64,
}

impl Leaving {
    fn ask_for_status(&self, client: &Client, session_id: &str) {
        self.status_asked.fetch_add(1, Ordering::SeqCst);
        let _ = client.send(&ClientMessage::Status { session_id: session_id.to_string() });
    }

    fn send_the_decision(&self, client: &Client, session_id: &str, decision: ClientMessage) -> Result<(), String> {
        let sent = client.send(&decision);
        self.something_changed(client, session_id);
        sent
    }

    fn something_changed(&self, client: &Client, session_id: &str) {
        self.heed_from.store(self.status_asked.load(Ordering::SeqCst) + 1, Ordering::SeqCst);
        self.ask_for_status(client, session_id);
    }

    fn send_keys(&self, client: &Client, session_id: &str, bytes: Vec<u8>) -> Result<(), String> {
        self.keys_sent.fetch_add(bytes.len() as u64, Ordering::SeqCst);
        client.send(&ClientMessage::Keys { session_id: session_id.to_string(), bytes, typed: self.keys_are_typed.load(Ordering::SeqCst) })
    }

    fn heard_status(&self, data: &serde_json::Value) {
        let count = |key: &str| data.get(key).and_then(serde_json::Value::as_u64);
        let state = data.get("state").and_then(serde_json::Value::as_str);
        let reading_again = state == Some(crate::session::state::State::WaitingUserInput.as_str())
            && data.get("input_waiting").and_then(serde_json::Value::as_bool) == Some(true)
            && count("input_consumed").zip(count("input_sent")).is_some_and(|(consumed, sent)| consumed >= sent);
        let taken = count("turns").is_some_and(|turns| turns > 0)
            || data.get("turn_failed").and_then(serde_json::Value::as_bool) == Some(true)
            || state == Some(crate::session::state::State::Running.as_str())
            || reading_again;
        if taken {
            self.first_turn_started.store(true, Ordering::SeqCst);
        }
        let heard = self.count_a_reply();
        self.take_the_verdict(heard, data);
    }

    fn count_a_reply(&self) -> Option<u64> {
        let heard = self.status_heard.fetch_add(1, Ordering::SeqCst) + 1;
        (heard >= self.heed_from.load(Ordering::SeqCst)).then_some(heard)
    }

    fn take_the_verdict(&self, heard: Option<u64>, data: &serde_json::Value) {
        let Some(heard) = heard else {
            return;
        };
        let count = |key: &str| data.get(key).and_then(serde_json::Value::as_u64);
        let said = |key: &str| data.get(key).and_then(serde_json::Value::as_bool);
        let asking = said("asking") == Some(true);
        if asking {
            self.asking.store(true, Ordering::SeqCst);
        }
        let state = data.get("state").and_then(serde_json::Value::as_str).unwrap_or_default();
        let reading = said("input_waiting") == Some(true) || said("answer_awaited") == Some(true);
        let fresh = count("input_sent").map(|sent| sent + 1);
        let all_read = fresh.filter(|_| count("input_consumed").zip(count("input_through")).is_some_and(|(consumed, through)| consumed >= through));
        let ready = all_read.filter(|_| reading);
        let idle = match said("worker_running") == Some(false) || said("waiting_permission") == Some(true) {
            true => fresh,
            false => all_read.filter(|_| reading && (asking || said("turn_failed") == Some(true) || settled_for_a_pipe(state))),
        };
        *self.verdict.lock().unwrap_or_else(|e| e.into_inner()) = Verdict { heard, ready_after: ready.unwrap_or(0), idle_after: idle.unwrap_or(0) };
    }

    fn the_verdict_now(&self) -> Verdict {
        let verdict = *self.verdict.lock().unwrap_or_else(|e| e.into_inner());
        match verdict.heard >= self.heed_from.load(Ordering::SeqCst) {
            true => verdict,
            false => Verdict::default(),
        }
    }

    fn ready_for_a_line(&self) -> bool {
        self.the_verdict_now().ready_after == self.keys_sent.load(Ordering::SeqCst) + 1
    }

    fn leave_once_idle(&self, client: &Client, session_id: &str) {
        self.keyboard_gone.store(true, Ordering::SeqCst);
        self.ask_for_status(client, session_id);
    }

    fn may_leave(&self) -> bool {
        self.keyboard_gone.load(Ordering::SeqCst) && self.the_verdict_now().idle_after == self.keys_sent.load(Ordering::SeqCst) + 1
    }

    fn leave_if_idle(&self, client: &Client, session_id: &str) {
        if self.may_leave() && !self.sent.swap(true, Ordering::SeqCst) {
            let _ = client.send(&ClientMessage::Detach { session_id: session_id.to_string() });
        }
    }
}

struct TypedBack {
    call_id: String,
    answer: Answer,
    typed: Option<String>,
}

impl TypedBack {
    fn into_the_decision(self, session_id: &str) -> ClientMessage {
        the_decision(session_id, &self.call_id, self.answer, self.typed)
    }
}

const ASKED_BY: char = '\u{1f}';

const PASTE_OPENS: &[u8] = b"\x1b[200~";
const PASTE_CLOSES: &[u8] = b"\x1b[201~";

fn last_at(bytes: &[u8], marker: &[u8]) -> Option<usize> {
    bytes.windows(marker.len()).rposition(|window| window == marker)
}

fn a_paste_opens(bytes: &[u8]) -> bool {
    last_at(bytes, PASTE_OPENS).is_some()
}

fn still_pasting(pasting: bool, bytes: &[u8]) -> bool {
    match (last_at(bytes, PASTE_OPENS), last_at(bytes, PASTE_CLOSES)) {
        (Some(opened), Some(closed)) => opened > closed,
        (Some(_), None) => true,
        (None, Some(_)) => false,
        (None, None) => pasting,
    }
}

fn held_call(asking: &str, call_id: &str) -> String {
    format!("{asking}{ASKED_BY}{call_id}")
}

fn the_decision(own: &str, held: &str, answer: Answer, typed: Option<String>) -> ClientMessage {
    let (session_id, call_id) = match held.split_once(ASKED_BY) {
        Some((asking, call_id)) if crate::session::live::is_id(asking) => (asking.to_string(), call_id.to_string()),
        _ => (own.to_string(), held.to_string()),
    };
    ClientMessage::PermDecide { session_id, call_id, answer, typed, reason: None }
}

fn typed_back(held: &mut Outstanding, call_id: String, line: String) -> TypedBack {
    if held.safety {
        held.typed.clear();
        held.call_id = None;
        held.answered.insert(call_id.clone());
        let given = !line.is_empty();
        return TypedBack { call_id, answer: if given { Answer::Once } else { Answer::Deny }, typed: given.then_some(line) };
    }
    let valid = match held.waiver_tool.as_deref() {
        Some(tool) => crate::cli::ui::permission::waiver_answer(tool, &line) == Some(crate::cli::run::PromptAnswer::Session),
        None => crate::sandbox::catastrophic::type_back_accepted(&line),
    };
    held.typed.clear();
    held.call_id = None;
    held.answered.insert(call_id.clone());
    TypedBack {
        call_id,
        answer: match (valid, held.waiver_tool.is_some()) {
            (true, true) => Answer::Session,
            (true, false) => Answer::Once,
            (false, _) => Answer::Deny,
        },
        typed: valid.then_some(line),
    }
}

fn settled_for_a_pipe(state: &str) -> bool {
    use crate::session::state::State;
    State::parse(state).is_some_and(|state| !matches!(state, State::Created | State::Queued | State::Running))
}

fn the_question(
    prompt: crate::cli::ui::permission::Prompt,
    facts: &[String],
    confirm: bool,
    needs_user_password: bool,
    width: usize,
) -> String {
    use crate::cli::ui::permission::{BORDER, printable_line};
    let paint = crate::cli::ui::Paint::from_no_color(false);
    let lines = match confirm {
        false => prompt.render(width, paint),
        true => {
            let border = crate::cli::ui::layout::rule(BORDER, width);
            let mut lines = vec![border.clone(), "CATASTROPHIC RISK".to_string(), border.clone()];
            lines.extend(facts.iter().map(|fact| format!("  {}", printable_line(fact))));
            lines.push(String::new());
            lines.push(if needs_user_password { "  Re-enter the user password to allow this command once. It is not shown.".into() } else { format!("  {}", crate::sandbox::catastrophic::CONFIRM_INSTRUCTION) });
            lines.push("  Enter alone denies it.".to_string());
            lines.push(border);
            lines
        }
    };
    format!("\r\n{}\r\n", lines.join("\r\n"))
}

#[derive(Debug, PartialEq, Eq)]
enum Typing {
    More,
    Abandoned,
    Done(String),
}

fn typed_so_far(held: &mut String, bytes: &[u8]) -> Typing {
    for byte in bytes {
        match byte {
            b'\r' | b'\n' => return Typing::Done(std::mem::take(held)),
            0x03 | 0x04 | 0x1b => return Typing::Abandoned,
            0x7f | 0x08 => {
                held.pop();
            }
            other if other.is_ascii_graphic() || *other == b' ' => {
                held.push(*other as char);
            }
            _ => {}
        }
    }
    Typing::More
}

fn decision_key(bytes: &[u8]) -> Option<Answer> {
    let [key] = bytes else { return None };
    match key.to_ascii_lowercase() {
        b'y' => Some(Answer::Once),
        b'n' => Some(Answer::Deny),
        b's' => Some(Answer::Session),
        b'f' => Some(Answer::Folder),
        b'p' => Some(Answer::Always),
        _ => None,
    }
}

pub fn read_only_notice() -> String {
    "\r\n  Read-only: another client holds interactive control of this session, \
     so this one receives its output and cannot type into it.\r\n  \
     `resolute detach <id>` from the interactive client releases it.\r\n\r\n"
        .to_string()
}

pub fn disconnect_notice(session_id: &str) -> String {
    format!(
        "Client disconnected. Session `{session_id}` continues running. \
         Reconnect with `resolute attach {session_id}`."
    )
}

#[cfg(test)]
mod read_ahead {
    use super::*;

    fn refused_with(line: &'static str) -> bool {
        let (client_side, server_side) = UnixStream::pair().unwrap();
        let client = Client { stream: Mutex::new(client_side), path: std::path::PathBuf::new(), ahead: Mutex::new(Vec::new()), reason: Mutex::new(None) };
        let server = std::thread::spawn(move || {
            let mut lines = BufReader::new(server_side.try_clone().unwrap());
            let mut out = server_side;
            let mut asked = String::new();
            lines.read_line(&mut asked).unwrap();
            out.write_all(format!("{line}\n").as_bytes()).unwrap();
            out.flush().unwrap();
        });
        let answered = client.request(&ClientMessage::DaemonStatus, |_| None::<Result<(), String>>);
        server.join().unwrap();
        assert!(answered.is_err(), "the control failed: an error frame was not an error");
        client.the_daemon_refused_this_connection()
    }

    #[test]
    fn a_refused_connection_is_known_by_its_reason_and_not_by_its_words() {
        assert!(refused_with(r#"{"type":"error","message":"Not served: a reworded refusal.","reason":"refused_connection"}"#), "a refusal carrying its reason was not known as one when its words changed");
        assert!(!refused_with(r#"{"type":"error","message":"Refused: this connection was opened by a process the daemon will not serve"}"#), "an error with no reason was taken as a refused connection by its words");
    }

    #[test]
    fn output_that_arrives_with_an_answer_is_read_whole_by_the_next_read() {
        let (client_side, server_side) = UnixStream::pair().unwrap();
        let client = Client { stream: Mutex::new(client_side), path: std::path::PathBuf::new(), ahead: Mutex::new(Vec::new()), reason: Mutex::new(None) };
        let server = std::thread::spawn(move || {
            let mut lines = BufReader::new(server_side.try_clone().unwrap());
            let mut out = server_side;
            let mut asked = String::new();
            lines.read_line(&mut asked).unwrap();
            let reply = ServerMessage::Reply { data: serde_json::json!({"session_id": "s_ahead"}) }.to_json().to_string();
            let output = ServerMessage::Output { session_id: "s_ahead".into(), bytes: vec![b'x'; 20_000] }.to_json().to_string();
            out.write_all(format!("{reply}\n{output}\n").as_bytes()).unwrap();
            out.flush().unwrap();
            asked.clear();
            lines.read_line(&mut asked).unwrap();
            let after = ServerMessage::Reply { data: serde_json::json!({"after": true}) }.to_json().to_string();
            out.write_all(format!("{after}\n").as_bytes()).unwrap();
            out.flush().unwrap();
        });
        let first = client.request(&ClientMessage::DaemonStatus, |frame| match frame {
            ServerMessage::Reply { data } => Some(Ok(data.clone())),
            _ => None,
        });
        let seen = std::cell::RefCell::new(0usize);
        let second = client.request(&ClientMessage::DaemonStatus, |frame| match frame {
            ServerMessage::Output { bytes, .. } => {
                *seen.borrow_mut() += bytes.len();
                None
            }
            ServerMessage::Reply { data } => Some(Ok(data.clone())),
            _ => None,
        });
        server.join().unwrap();
        assert_eq!(first.unwrap()["session_id"], "s_ahead", "the control failed: the first answer was not read");
        assert!(second.as_ref().is_ok_and(|data| data["after"] == true), "a frame the daemon sent right after an answer was lost or read from its middle: {second:?}");
        assert_eq!(*seen.borrow(), 20_000, "the output sent right after an answer did not reach the next read whole");
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_question_that_comes_while_another_is_open_waits_its_turn_and_every_one_is_refused_when_input_ends() {
        let mut held = super::Outstanding::default();
        let parent = super::held_call("s_00000000000000000000000000000001", "call_1");
        let child = super::held_call("s_00000000000000000000000000000002", "call_1");
        held.call_id = Some(parent.clone());
        held.waiting.push_back(super::Waiting { call_id: child.clone(), ..Default::default() });
        held.take_up_the_next_question();
        assert_eq!(held.call_id.as_deref(), Some(parent.as_str()), "a waiting question replaced the open one");
        held.call_id = None;
        held.take_up_the_next_question();
        assert_eq!(held.call_id.as_deref(), Some(child.as_str()), "the question that waited was not taken up after the first was answered");
        held.waiting.push_back(super::Waiting { call_id: parent.clone(), ..Default::default() });
        let open = held.every_open_question();
        assert_eq!(open, vec![child.clone(), parent.clone()], "input ended and an open question was left waiting");
        assert!(held.every_open_question().is_empty(), "a question was refused twice");
    }

    #[test]
    fn a_decision_goes_to_the_session_that_asked_even_when_a_call_id_carries_the_separator() {
        let own = "s_00000000000000000000000000000001";
        let child = "s_00000000000000000000000000000002";
        let decided = |held: &str| match super::the_decision(own, held, crate::daemon::protocol::Answer::Deny, None) {
            crate::daemon::protocol::ClientMessage::PermDecide { session_id, call_id, .. } => (session_id, call_id),
            _ => unreachable!(),
        };
        assert_eq!(decided(&super::held_call(child, "call_1")), (child.to_string(), "call_1".to_string()));
        assert_eq!(decided(&super::held_call(own, "call_1")), (own.to_string(), "call_1".to_string()));
        let forged = format!("{child}{}call_9", super::ASKED_BY);
        assert_eq!(decided(&super::held_call(own, &forged)), (own.to_string(), forged.clone()), "a call id the provider chose sent the answer to another session");
    }

    const SETTLED_WAITING: std::time::Duration = std::time::Duration::from_millis(750);

    #[test]
    fn a_socket_this_account_may_not_open_is_not_called_a_stopped_daemon() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::storage::scratch::root().join(format!("client-socket-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let absent = Client::connect(&dir.join("absent.sock")).expect_err("the control failed: nothing listens there");
        assert!(absent.starts_with("Daemon not running"), "the control failed: {absent}");
        let path = dir.join("held.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let refused = Client::connect(&path).err();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let Some(refused) = refused else {
            crate::enforcement::stood_down(
                "a socket this account may not open",
                Some("this account opened a mode-000 socket, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        };
        assert!(
            !refused.starts_with("Daemon not running") && refused.contains("held.sock"),
            "a daemon that is running and refused this account was reported as not running: {refused}"
        );
    }

    #[test]
    fn a_run_that_finds_no_daemon_says_so_and_starts_nothing() {
        let dir = crate::storage::scratch::root().join(format!(
            "client-start-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("resolute.sock");
        std::fs::write(&socket, "").unwrap();
        let said = Client::connect(&socket)
            .expect_err("a socket nothing listens on was taken for a daemon");
        assert_eq!(said, how_to_start_the_daemon());
        assert!(socket.exists(), "the client removed a socket file it does not own");
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;
    use crate::daemon::perm::Broker;
    use crate::daemon::registry::Registry;
    use std::time::{Duration, Instant};

    struct Rig {
        dir: std::path::PathBuf,
        registry: Registry,
        client: Arc<Client>,
    }

    fn rig(tag: &str) -> Rig {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-client-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).unwrap();
        std::fs::create_dir_all(dir.join("proj")).unwrap();

        let registry = Registry::new(dir.join("home"), Broker::new());
        let (client_side, server_side) = UnixStream::pair().unwrap();
        let served = registry.clone();
        let mcp = std::sync::Arc::new(crate::mcp::listen::Control::new(
            registry.clone(),
            crate::storage::Layout::at(dir.join("home")),
            crate::mcp::provider::Settings::default(),
            crate::storage::perms::Policy::default(),
        ));
        std::thread::spawn(move || crate::daemon::conn::serve(server_side, served, mcp));

        Rig {
            dir,
            registry,
            client: Arc::new(Client {
                stream: Mutex::new(client_side),
                ahead: Mutex::new(Vec::new()), reason: Mutex::new(None),
                path: std::path::PathBuf::from("/pair"),
            }),
        }
    }

    #[test]
    fn a_promoted_terminal_sends_its_current_dimensions() {
        use std::io::{BufRead as _, Write as _};
        let (client_side, server_side) = UnixStream::pair().unwrap();
        let client = Arc::new(Client {
            stream: Mutex::new(client_side), ahead: Mutex::new(Vec::new()),
            reason: Mutex::new(None), path: std::path::PathBuf::from("/pair"),
        });
        let daemon = std::thread::spawn(move || {
            server_side.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
            let mut lines = std::io::BufReader::new(server_side.try_clone().unwrap());
            let mut out = server_side;
            let mut line = String::new();
            lines.read_line(&mut line).unwrap();
            for role in [crate::daemon::protocol::Role::ReadOnly, crate::daemon::protocol::Role::Interactive] {
                writeln!(out, "{}", ServerMessage::Attached { session_id: "s_size".into(), role, state: "running".into() }.to_json()).unwrap();
            }
            let mut resize = None;
            loop {
                line.clear();
                match lines.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let frame: serde_json::Value = serde_json::from_str(&line).unwrap();
                        if frame["type"] == "resize" {
                            resize = Some(frame);
                            break;
                        }
                    }
                }
            }
            writeln!(out, "{}", ServerMessage::Closed { session_id: "s_size".into(), state: "detached".into(), reason: "done".into() }.to_json()).unwrap();
            resize
        });
        let mut screen = Vec::new();
        let ended = attach(client, "s_size", (std::io::empty(), false), &mut screen, (1, 1), false);
        let resize = daemon.join().unwrap().expect("promotion did not send terminal dimensions");
        assert!(ended.is_ok(), "{ended:?}");
        let current = crate::cli::ui::term::Size::current();
        assert_eq!(resize["cols"], serde_json::json!(current.width as u16));
        assert_eq!(resize["rows"], serde_json::json!(current.height as u16));
        assert_eq!(resize["session_id"], "s_size");
    }

    #[test]
    fn a_terminal_whose_keyboard_ends_leaves_when_the_turn_does_and_not_before() {
        use std::io::{BufRead as _, Write as _};
        let (client_side, server_side) = UnixStream::pair().unwrap();
        let client = Arc::new(Client {
            stream: Mutex::new(client_side),
                ahead: Mutex::new(Vec::new()), reason: Mutex::new(None),
            path: std::path::PathBuf::from("/pair"),
        });
        let daemon = std::thread::spawn(move || {
            let mut lines = std::io::BufReader::new(server_side.try_clone().unwrap());
            let mut out = server_side;
            let mut asked = String::new();
            lines.read_line(&mut asked).unwrap();
            let frame = |message: ServerMessage| format!("{}", message.to_json());
            writeln!(out, "{}", frame(ServerMessage::Attached {
                session_id: "s_eof".into(),
                role: crate::daemon::protocol::Role::Interactive,
                state: "running".into(),
            }))
            .unwrap();
            writeln!(out, "{}", frame(ServerMessage::State { session_id: "s_eof".into(), state: "waiting_user_input".into() })).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(50));
            writeln!(out, "{}", frame(ServerMessage::State { session_id: "s_eof".into(), state: "running".into() })).unwrap();
            lines.get_ref().set_read_timeout(Some(std::time::Duration::from_millis(1200))).unwrap();
            let mut sent = 0;
            let during_the_turn = a_line_answering_status(&mut lines, &mut out, ("s_eof", "running", false), &mut sent);
            lines.get_ref().set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
            writeln!(out, "{}", frame(ServerMessage::State { session_id: "s_eof".into(), state: "waiting_user_input".into() })).unwrap();
            let after = a_line_answering_status(&mut lines, &mut out, ("s_eof", "waiting_user_input", true), &mut sent);
            writeln!(out, "{}", frame(ServerMessage::Closed {
                session_id: "s_eof".into(),
                state: "detached".into(),
                reason: "client disconnected".into(),
            }))
            .unwrap();
            (during_the_turn, after)
        });
        let mut screen = Vec::new();
        let ended = attach(Arc::clone(&client), "s_eof", (std::io::empty(), false), &mut screen, (80, 24), false);
        let (during_the_turn, after) = daemon.join().unwrap();
        assert!(
            during_the_turn.is_empty(),
            "the terminal left while the turn was still running: {during_the_turn}"
        );
        assert!(
            after.contains("detach") && after.contains("s_eof"),
            "a terminal with no keyboard left waiting at the prompt did not leave: {after:?}"
        );
        assert_eq!(ended.as_ref().map(|closing| closing.reason.as_str()), Ok("client disconnected"));
    }

    #[test]
    fn an_attached_terminal_waits_through_a_quiet_spell_for_the_session_to_close() {
        use std::io::{BufRead as _, Write as _};
        let (client_side, server_side) = UnixStream::pair().unwrap();
        client_side
            .set_read_timeout(Some(std::time::Duration::from_millis(200)))
            .unwrap();
        let client = Arc::new(Client {
            stream: Mutex::new(client_side),
                ahead: Mutex::new(Vec::new()), reason: Mutex::new(None),
            path: std::path::PathBuf::from("/pair"),
        });
        let daemon = std::thread::spawn(move || {
            let mut asked = String::new();
            std::io::BufReader::new(server_side.try_clone().unwrap()).read_line(&mut asked).unwrap();
            let mut out = server_side;
            let attached = ServerMessage::Attached {
                session_id: "s_quiet".into(),
                role: crate::daemon::protocol::Role::Interactive,
                state: "running".into(),
            };
            writeln!(out, "{}", attached.to_json()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(700));
            let closed = ServerMessage::Closed {
                session_id: "s_quiet".into(),
                state: "completed".into(),
                reason: "session ended".into(),
            };
            writeln!(out, "{}", closed.to_json()).unwrap();
            asked
        });
        let mut screen = Vec::new();
        let ended = attach(Arc::clone(&client), "s_quiet", (std::io::empty(), false), &mut screen, (80, 24), false);
        let asked = daemon.join().unwrap();
        assert!(asked.contains("s_quiet"), "the attach never reached the daemon, so nothing was measured: {asked}");
        assert_eq!(
            ended.as_ref().map(|closing| closing.reason.as_str()),
            Ok("session ended"),
            "a terminal that heard nothing for longer than a request waits gave up on a session that was still running"
        );
    }

    #[test]
    fn a_piped_answer_typed_before_the_question_arrives_waits_for_the_question() {
        use std::io::{BufRead as _, Write as _};
        let (client_side, server_side) = UnixStream::pair().unwrap();
        let client = Arc::new(Client {
            stream: Mutex::new(client_side),
                ahead: Mutex::new(Vec::new()), reason: Mutex::new(None),
            path: std::path::PathBuf::from("/pair"),
        });
        let daemon = std::thread::spawn(move || {
            let mut lines = std::io::BufReader::new(server_side.try_clone().unwrap());
            let mut out = server_side;
            let frame = |message: ServerMessage| format!("{}", message.to_json());
            let mut asked = String::new();
            lines.read_line(&mut asked).unwrap();
            writeln!(out, "{}", frame(ServerMessage::Attached {
                session_id: "s_slow".into(),
                role: crate::daemon::protocol::Role::Interactive,
                state: "waiting_user_input".into(),
            }))
            .unwrap();
            let mut sent = 0;
            let first = a_line_answering_status(&mut lines, &mut out, ("s_slow", "waiting_user_input", true), &mut sent);
            std::thread::sleep(SETTLED_WAITING + SETTLED_WAITING / 2);
            writeln!(out, "{}", frame(ServerMessage::State { session_id: "s_slow".into(), state: "running".into() })).unwrap();
            writeln!(out, "{}", frame(ServerMessage::PermRequest { needs_user_password: false,
                session_id: "s_slow".into(),
                call_id: "c_slow".into(),
                tool: "Bash".into(),
                summary: "sudo apt update".into(),
                whole: "sudo apt update".into(),
                classification: "execute".into(),
                sandbox: String::new(),
                grant_scope: String::new(),
                folder_scope: String::new(),
                facts: vec!["Command: sudo apt update".into()],
                details: Vec::new(),
                kind: "single".into(),
                heading: String::new(),
                confirm: true,
            }))
            .unwrap();
            let second = a_line_answering_status(&mut lines, &mut out, ("s_slow", "running", false), &mut sent);
            writeln!(out, "{}", frame(ServerMessage::Closed {
                session_id: "s_slow".into(),
                state: "detached".into(),
                reason: "client disconnected".into(),
            }))
            .unwrap();
            (first, second)
        });
        let piped = std::io::Cursor::new(format!("run it with sudo\n{}\n", crate::sandbox::catastrophic::CONFIRM_PHRASE));
        let mut screen = Vec::new();
        let _ = attach(Arc::clone(&client), "s_slow", (piped, false), &mut screen, (80, 24), true);
        let (first, second) = daemon.join().unwrap();
        let message_on_the_wire: String = "run it with sudo\n".bytes().map(|byte| format!("{byte:02x}")).collect();
        assert!(
            first.contains("\"type\":\"keys\"") && first.contains(&message_on_the_wire),
            "the first piped line did not reach the daemon as the message, so nothing is measured: {first:?}"
        );
        assert!(
            second.contains("\"type\":\"perm.decide\"") && second.contains(crate::sandbox::catastrophic::CONFIRM_PHRASE),
            "the phrase piped after the message was handed over before the daemon asked for it, so the question was left unanswered: {second:?}"
        );
    }

    fn a_fake_daemon(session: &str) -> (Arc<Client>, UnixStream) {
        let (client_side, server_side) = UnixStream::pair().unwrap();
        let client = Arc::new(Client {
            stream: Mutex::new(client_side),
                ahead: Mutex::new(Vec::new()), reason: Mutex::new(None),
            path: std::path::PathBuf::from(format!("/pair-{session}")),
        });
        (client, server_side)
    }

    fn a_line_that_is_not_a_status_request(lines: &mut std::io::BufReader<UnixStream>) -> String {
        let mut line = String::new();
        loop {
            line.clear();
            match lines.read_line(&mut line) {
                Ok(0) | Err(_) => return String::new(),
                Ok(_) if line.contains("\"type\":\"status\"") || line.contains("\"type\":\"resize\"") => continue,
                Ok(_) => return line.clone(),
            }
        }
    }

    fn keys_in(line: &str) -> u64 {
        serde_json::from_str::<serde_json::Value>(line)
            .ok()
            .filter(|asked| asked["type"] == "keys")
            .and_then(|asked| asked["bytes"].as_str().map(|hex| hex.len() as u64 / 2))
            .unwrap_or(0)
    }

    fn a_status_reply(session: &str, state: &str, sent: u64, read: u64, reading: bool) -> ServerMessage {
        ServerMessage::Reply {
            data: serde_json::json!({
                "session_id": session, "state": state, "asking": false, "input_waiting": reading, "worker_running": true,
                "input_sent": sent, "input_through": sent, "input_consumed": read,
            }),
        }
    }

    fn a_line_answering_status(lines: &mut std::io::BufReader<UnixStream>, out: &mut UnixStream, (session, state, reading): (&str, &str, bool), sent: &mut u64) -> String {
        use std::io::{BufRead as _, Write as _};
        let mut line = String::new();
        loop {
            line.clear();
            match lines.read_line(&mut line) {
                Ok(0) | Err(_) => return String::new(),
                Ok(_) if line.contains("\"type\":\"status\"") => {
                    let _ = writeln!(out, "{}", a_status_reply(session, state, *sent, *sent, reading).to_json());
                }
                Ok(_) if line.contains("\"type\":\"resize\"") => continue,
                Ok(_) => {
                    *sent += keys_in(&line);
                    return line.clone();
                }
            }
        }
    }

    fn a_typed_question(session: &str) -> ServerMessage {
        ServerMessage::PermRequest { needs_user_password: false,
            session_id: session.into(),
            call_id: "c_typed".into(),
            tool: "Bash".into(),
            summary: "sudo apt update".into(),
            whole: "sudo apt update".into(),
            classification: "execute".into(),
            sandbox: String::new(),
            grant_scope: String::new(),
            folder_scope: String::new(),
            facts: vec!["Command: sudo apt update".into()],
            details: Vec::new(),
            kind: "single".into(),
            heading: String::new(),
            confirm: true,
        }
    }

    fn a_status_reply_with_turns(session: &str, state: &str, reading: bool, sent: u64, turns: u64) -> String {
        ServerMessage::Reply {
            data: serde_json::json!({
                "session_id": session, "state": state, "asking": false, "input_waiting": reading, "worker_running": true,
                "input_sent": sent, "input_through": sent, "input_consumed": sent, "turns": turns, "turn_failed": false,
            }),
        }
        .to_json()
        .to_string()
    }

    fn the_first_line_reported(session: &'static str, state: &'static str, reading: bool, turns: u64, listen_for: std::time::Duration) -> (Option<std::time::Duration>, String) {
        use std::io::{BufRead as _, Write as _};
        let (client, server_side) = a_fake_daemon(session);
        let daemon = std::thread::spawn(move || {
            let mut lines = std::io::BufReader::new(server_side.try_clone().unwrap());
            let mut out = server_side;
            let frame = |message: ServerMessage| format!("{}", message.to_json());
            let mut asked = String::new();
            lines.read_line(&mut asked).unwrap();
            let attached_at = std::time::Instant::now();
            writeln!(out, "{}", frame(ServerMessage::Attached { session_id: session.into(), role: crate::daemon::protocol::Role::Interactive, state: "waiting_user_input".into() })).unwrap();
            writeln!(out, "{}", frame(ServerMessage::State { session_id: session.into(), state: "waiting_user_input".into() })).unwrap();
            lines.get_ref().set_read_timeout(Some(std::time::Duration::from_millis(100))).unwrap();
            let mut first = None;
            let mut line = String::new();
            while attached_at.elapsed() < listen_for && first.is_none() {
                line.clear();
                match lines.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) if line.contains("\"type\":\"status\"") => {
                        writeln!(out, "{}", a_status_reply_with_turns(session, state, reading, 0, turns)).unwrap();
                    }
                    Ok(_) if line.contains("\"type\":\"keys\"") => first = Some((attached_at.elapsed(), line.clone())),
                    _ => {}
                }
            }
            writeln!(out, "{}", frame(ServerMessage::Closed { session_id: session.into(), state: "detached".into(), reason: "client disconnected".into() })).unwrap();
            first
        });
        let piped = std::io::Cursor::new("hello\n".to_string());
        let mut screen = Vec::new();
        let _ = attach_rendered(Arc::clone(&client), session, (piped, false), &mut screen, (80, 24), true, crate::cli::ui::Paint::from_no_color(false), false, true, Vec::new());
        match daemon.join().unwrap() {
            Some((after, line)) => (Some(after), line),
            None => (None, String::new()),
        }
    }

    #[test]
    fn the_first_piped_line_goes_in_as_soon_as_the_daemon_reports_the_first_turn_taken() {
        let (after, line) = the_first_line_reported("s_taken", "waiting_user_input", true, 1, SETTLED_WAITING * 12);
        let after = after.unwrap_or_else(|| panic!("the first piped line never reached a session whose first turn the daemon reported taken"));
        assert!(line.contains(&"hello\n".bytes().map(|byte| format!("{byte:02x}")).collect::<String>()), "the control failed: the line on the wire is not the piped line: {line}");
        assert!(after < SETTLED_WAITING * 4, "the first piped line waited {after:?} on a clock although the daemon reported the first turn already taken");
    }

    #[test]
    fn the_first_piped_line_goes_in_when_the_daemon_reports_the_first_task_taken_and_the_session_reading_again() {
        let (after, line) = the_first_line_reported("s_back_at_its_prompt", "waiting_user_input", true, 0, SETTLED_WAITING * 12);
        assert!(after.is_some(), "a first task that never reached the model, with the session back at its prompt and every byte read, held the next piped line for good: {line}");
    }

    #[test]
    fn the_first_piped_line_is_held_while_the_daemon_reports_the_first_turn_not_yet_taken() {
        let (after, line) = the_first_line_reported("s_not_taken", "created", false, 0, SETTLED_WAITING * 11);
        assert!(after.is_none(), "the first piped line went in after {after:?} although the daemon still reported no turn taken, so it would be read before the session's first task: {line}");
    }

    #[test]
    fn the_first_piped_line_waits_through_the_pause_before_a_sessions_first_turn() {
        use std::io::{BufRead as _, Write as _};
        let (client, server_side) = a_fake_daemon("s_first");
        let daemon = std::thread::spawn(move || {
            let mut lines = std::io::BufReader::new(server_side.try_clone().unwrap());
            let mut out = server_side;
            let frame = |message: ServerMessage| format!("{}", message.to_json());
            let mut asked = String::new();
            lines.read_line(&mut asked).unwrap();
            writeln!(out, "{}", frame(ServerMessage::Attached { session_id: "s_first".into(), role: crate::daemon::protocol::Role::Interactive, state: "running".into() })).unwrap();
            writeln!(out, "{}", frame(ServerMessage::State { session_id: "s_first".into(), state: "waiting_user_input".into() })).unwrap();
            std::thread::sleep(SETTLED_WAITING * 2);
            writeln!(out, "{}", frame(ServerMessage::State { session_id: "s_first".into(), state: "running".into() })).unwrap();
            writeln!(out, "{}", frame(a_typed_question("s_first"))).unwrap();
            let first = a_line_that_is_not_a_status_request(&mut lines);
            writeln!(out, "{}", frame(ServerMessage::Closed { session_id: "s_first".into(), state: "detached".into(), reason: "client disconnected".into() })).unwrap();
            first
        });
        let piped = std::io::Cursor::new(format!("{}\n", crate::sandbox::catastrophic::CONFIRM_PHRASE));
        let mut screen = Vec::new();
        let _ = attach_rendered(Arc::clone(&client), "s_first", (piped, false), &mut screen, (80, 24), true, crate::cli::ui::Paint::from_no_color(false), false, true, Vec::new());
        let first = daemon.join().unwrap();
        assert!(
            first.contains("\"type\":\"perm.decide\"") && first.contains(crate::sandbox::catastrophic::CONFIRM_PHRASE),
            "the first piped answer went in as plain input during the pause between the session's start and its first turn, so the question the turn asked was left unanswered: {first:?}"
        );
    }

    #[test]
    fn a_piped_line_handed_into_a_running_turn_waits_for_the_turn_whatever_the_daemon_draws() {
        use std::io::{BufRead as _, Write as _};
        let (client, server_side) = a_fake_daemon("s_drawing");
        let daemon = std::thread::spawn(move || {
            let mut lines = std::io::BufReader::new(server_side.try_clone().unwrap());
            let mut out = server_side;
            let frame = |message: ServerMessage| format!("{}", message.to_json());
            let mut asked = String::new();
            lines.read_line(&mut asked).unwrap();
            writeln!(out, "{}", frame(ServerMessage::Attached { session_id: "s_drawing".into(), role: crate::daemon::protocol::Role::Interactive, state: "running".into() })).unwrap();
            let mut sent = 0;
            let first = a_line_answering_status(&mut lines, &mut out, ("s_drawing", "running", true), &mut sent);
            for _ in 0..5 {
                std::thread::sleep(std::time::Duration::from_millis(200));
                writeln!(out, "{}", frame(ServerMessage::Output { session_id: "s_drawing".into(), bytes: b"working\r\n".to_vec() })).unwrap();
            }
            std::thread::sleep(SETTLED_WAITING * 2);
            writeln!(out, "{}", frame(a_typed_question("s_drawing"))).unwrap();
            let second = a_line_that_is_not_a_status_request(&mut lines);
            writeln!(out, "{}", frame(ServerMessage::Closed { session_id: "s_drawing".into(), state: "detached".into(), reason: "client disconnected".into() })).unwrap();
            (first, second)
        });
        let piped = std::io::Cursor::new(format!("run it with sudo\n{}\n", crate::sandbox::catastrophic::CONFIRM_PHRASE));
        let mut screen = Vec::new();
        let _ = attach(Arc::clone(&client), "s_drawing", (piped, false), &mut screen, (80, 24), true);
        let (first, second) = daemon.join().unwrap();
        assert!(first.contains("\"type\":\"keys\""), "the control failed: the first piped line did not reach the daemon: {first:?}");
        assert!(
            second.contains("\"type\":\"perm.decide\"") && second.contains(crate::sandbox::catastrophic::CONFIRM_PHRASE),
            "a line piped behind a running turn was handed over while the turn still ran, because the daemon drew something or four seconds passed, so the question asked at the end of the turn was left unanswered: {second:?}"
        );
    }

    #[test]
    fn a_status_reply_to_a_request_sent_before_the_hand_over_does_not_release_the_next_piped_line() {
        use std::io::{BufRead as _, Write as _};
        let (client, server_side) = a_fake_daemon("s_stale");
        let daemon = std::thread::spawn(move || {
            let mut lines = std::io::BufReader::new(server_side.try_clone().unwrap());
            let mut out = server_side;
            let frame = |message: ServerMessage| format!("{}", message.to_json());
            let mut asked = String::new();
            lines.read_line(&mut asked).unwrap();
            writeln!(out, "{}", frame(ServerMessage::Attached { session_id: "s_stale".into(), role: crate::daemon::protocol::Role::Interactive, state: "waiting_user_input".into() })).unwrap();
            let mut status_requests = 0usize;
            let mut first = String::new();
            while first.is_empty() {
                let mut line = String::new();
                if lines.read_line(&mut line).unwrap_or(0) == 0 { break; }
                if line.contains("\"type\":\"status\"") {
                    status_requests += 1;
                    writeln!(out, "{}", frame(a_status_reply("s_stale", "waiting_user_input", 0, 0, true))).unwrap();
                } else if !line.contains("\"type\":\"resize\"") { first = line; }
            }
            writeln!(out, "{}", frame(ServerMessage::Reply { data: serde_json::json!({"session_id": "s_stale", "state": "waiting_user_input", "asking": true, "input_waiting": true, "input_sent": 0, "input_through": 0, "input_consumed": 0}) })).unwrap();
            std::thread::sleep(SETTLED_WAITING * 2);
            writeln!(out, "{}", frame(ServerMessage::State { session_id: "s_stale".into(), state: "running".into() })).unwrap();
            writeln!(out, "{}", frame(a_typed_question("s_stale"))).unwrap();
            let second = a_line_that_is_not_a_status_request(&mut lines);
            writeln!(out, "{}", frame(ServerMessage::Closed { session_id: "s_stale".into(), state: "detached".into(), reason: "client disconnected".into() })).unwrap();
            (status_requests, first, second)
        });
        let piped = std::io::Cursor::new(format!("run it with sudo\n{}\n", crate::sandbox::catastrophic::CONFIRM_PHRASE));
        let mut screen = Vec::new();
        let _ = attach(Arc::clone(&client), "s_stale", (piped, false), &mut screen, (80, 24), true);
        let (status_requests, first, second) = daemon.join().unwrap();
        assert!(status_requests >= 1, "the control failed: the client sent no status request before its first line, so no reply could be stale");
        assert!(first.contains("\"type\":\"keys\""), "the control failed: the first piped line did not reach the daemon: {first:?}");
        assert!(
            second.contains("\"type\":\"perm.decide\"") && second.contains(crate::sandbox::catastrophic::CONFIRM_PHRASE),
            "a status reply about the question the first line answered, sent before that line was handed over and answered after it, released the next line as plain input: {second:?}"
        );
    }

    #[test]
    fn a_client_whose_input_ended_leaves_at_the_next_idle_whatever_order_the_frames_came_in() {
        let dir = crate::storage::scratch::root().join(format!("client-leaves-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("resolute.sock");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let detached = Arc::new(AtomicBool::new(false));
        let heard_detach = Arc::clone(&detached);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let heard_detach = Arc::clone(&heard_detach);
                std::thread::spawn(move || {
                    let reader = BufReader::new(stream.try_clone().unwrap());
                    let send = |stream: &mut UnixStream, message: ServerMessage| {
                        let _ = stream.write_all(encode(&message.to_json()).as_bytes());
                        let _ = stream.flush();
                    };
                    for line in reader.lines() {
                        let Ok(line) = line else { return };
                        let asked: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
                        match asked["type"].as_str().unwrap_or_default() {
                            "session.attach" => {
                                send(&mut stream, ServerMessage::Attached { session_id: "s_late".into(), role: crate::daemon::protocol::Role::Interactive, state: "detached".into() });
                                send(&mut stream, ServerMessage::State { session_id: "s_late".into(), state: "waiting_user_input".into() });
                                send(&mut stream, ServerMessage::State { session_id: "s_late".into(), state: "running".into() });
                            }
                            "status" => send(&mut stream, ServerMessage::Reply { data: serde_json::json!({"session_id": "s_late", "state": "waiting_user_input", "input_waiting": true, "input_sent": 0, "input_through": 0, "input_consumed": 0}) }),
                            "detach" => {
                                heard_detach.store(true, Ordering::SeqCst);
                                send(&mut stream, ServerMessage::Closed { session_id: "s_late".into(), state: "waiting_user_input".into(), reason: "detached".into() });
                                return;
                            }
                            _ => {}
                        }
                    }
                });
            }
        });
        let client = Arc::new(Client::connect(&path).unwrap());
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut screen = Painted::default();
            let _ = done.send(attach(client, "s_late", (std::io::empty(), false), &mut screen, (80, 24), false).is_ok());
        });
        let returned = finished.recv_timeout(Duration::from_secs(20));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            detached.load(Ordering::SeqCst) && returned == Ok(true),
            "with its input closed and the session idle, the client waited for ever because a stale `running` frame arrived after `waiting_user_input` (detach sent: {}, returned: {returned:?})",
            detached.load(Ordering::SeqCst)
        );
    }

    #[test]
    fn a_piped_client_does_not_leave_while_the_daemon_is_still_carrying_out_its_last_line() {
        use std::io::{BufRead as _, Write as _};
        let (client, server_side) = a_fake_daemon("s_ending");
        let daemon = std::thread::spawn(move || {
            let mut lines = std::io::BufReader::new(server_side.try_clone().unwrap());
            let mut out = server_side;
            let frame = |message: ServerMessage| format!("{}", message.to_json());
            let mut asked = String::new();
            lines.read_line(&mut asked).unwrap();
            writeln!(out, "{}", frame(ServerMessage::Attached { session_id: "s_ending".into(), role: crate::daemon::protocol::Role::Interactive, state: "waiting_user_input".into() })).unwrap();
            let mut sent = 0;
            let task = a_line_answering_status(&mut lines, &mut out, ("s_ending", "waiting_user_input", true), &mut sent);
            let end = a_line_answering_status(&mut lines, &mut out, ("s_ending", "waiting_user_input", true), &mut sent);
            writeln!(out, "{}", frame(ServerMessage::State { session_id: "s_ending".into(), state: "waiting_user_input".into() })).unwrap();
            lines.get_ref().set_read_timeout(Some(SETTLED_WAITING * 4)).unwrap();
            let while_ending = a_line_answering_status(&mut lines, &mut out, ("s_ending", "waiting_user_input", false), &mut sent);
            writeln!(out, "{}", frame(ServerMessage::Closed { session_id: "s_ending".into(), state: "completed".into(), reason: "session ended".into() })).unwrap();
            (task, end, while_ending)
        });
        let piped = std::io::Cursor::new("do the thing\n/end\n");
        let mut screen = Vec::new();
        let ended = attach(Arc::clone(&client), "s_ending", (piped, false), &mut screen, (80, 24), true);
        let (task, end, while_ending) = daemon.join().unwrap();
        assert!(
            task.contains("\"type\":\"keys\"") && end.contains("\"type\":\"keys\""),
            "the control failed: the two piped lines did not both reach the daemon: {task:?} {end:?}"
        );
        assert!(
            while_ending.is_empty(),
            "the client sent {while_ending:?} while the daemon had read its last line and was still carrying it out"
        );
        assert_eq!(ended.map(|closing| closing.state), Ok(Some(crate::session::state::State::Completed)));
    }

    #[test]
    fn a_piped_answer_waits_for_a_question_asked_after_the_daemon_read_the_message() {
        use std::io::{BufRead as _, Write as _};
        let (client, server_side) = a_fake_daemon("s_asks_late");
        let daemon = std::thread::spawn(move || {
            let mut lines = std::io::BufReader::new(server_side.try_clone().unwrap());
            let mut out = server_side;
            let frame = |message: ServerMessage| format!("{}", message.to_json());
            let mut asked = String::new();
            lines.read_line(&mut asked).unwrap();
            writeln!(out, "{}", frame(ServerMessage::Attached { session_id: "s_asks_late".into(), role: crate::daemon::protocol::Role::Interactive, state: "waiting_user_input".into() })).unwrap();
            let mut sent = 0;
            let first = a_line_answering_status(&mut lines, &mut out, ("s_asks_late", "waiting_user_input", true), &mut sent);
            writeln!(out, "{}", frame(ServerMessage::Output { session_id: "s_asks_late".into(), bytes: b"run it with sudo\r\n".to_vec() })).unwrap();
            lines.get_ref().set_read_timeout(Some(SETTLED_WAITING * 4)).unwrap();
            let early = a_line_answering_status(&mut lines, &mut out, ("s_asks_late", "waiting_user_input", false), &mut sent);
            lines.get_ref().set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
            writeln!(out, "{}", frame(a_typed_question("s_asks_late"))).unwrap();
            let second = a_line_answering_status(&mut lines, &mut out, ("s_asks_late", "waiting_user_input", false), &mut sent);
            writeln!(out, "{}", frame(ServerMessage::Closed { session_id: "s_asks_late".into(), state: "detached".into(), reason: "client disconnected".into() })).unwrap();
            (first, early, second)
        });
        let piped = std::io::Cursor::new(format!("run it with sudo\n{}\n", crate::sandbox::catastrophic::CONFIRM_PHRASE));
        let mut screen = Vec::new();
        let _ = attach(Arc::clone(&client), "s_asks_late", (piped, false), &mut screen, (80, 24), true);
        let (first, early, second) = daemon.join().unwrap();
        assert!(first.contains("\"type\":\"keys\""), "the control failed: the first piped line did not reach the daemon: {first:?}");
        assert!(
            early.is_empty(),
            "the next piped line went in as a new message while the daemon had read the first and not yet asked its question: {early:?}"
        );
        assert!(
            second.contains("\"type\":\"perm.decide\"") && second.contains(crate::sandbox::catastrophic::CONFIRM_PHRASE),
            "the piped answer did not answer the question the daemon asked once it had read the message: {second:?}"
        );
    }

    #[test]
    fn a_status_reply_asked_before_a_decision_releases_nothing_after_it() {
        let (client, _daemon) = a_fake_daemon("s_decided");
        let leaving = Leaving::default();
        leaving.ask_for_status(&client, "s_decided");
        let heard = leaving.count_a_reply();
        let decision = ClientMessage::PermDecide { session_id: "s_decided".into(), call_id: "c_1".into(), answer: Answer::Once, typed: None, reason: None };
        leaving.send_the_decision(&client, "s_decided", decision).unwrap();
        leaving.keyboard_gone.store(true, Ordering::SeqCst);
        let before_the_decision = serde_json::json!({
            "session_id": "s_decided", "state": "waiting_permission", "asking": false, "input_waiting": true, "worker_running": true,
            "waiting_permission": true, "input_sent": 0, "input_through": 0, "input_consumed": 0,
        });
        leaving.take_the_verdict(heard, &before_the_decision);
        assert!(heard.is_some(), "the control failed: the reply was not counted as fresh when it arrived");
        assert!(!leaving.ready_for_a_line(), "a status computed before this client's decision released the next piped line");
        assert!(!leaving.may_leave(), "a status computed before this client's decision let the client leave while the decision was being carried out");
    }

    #[test]
    fn a_daemon_that_accepts_and_never_answers_is_reported_rather_than_waited_on() {
        let (client_side, _server_side) = UnixStream::pair().unwrap();
        client_side
            .set_read_timeout(Some(std::time::Duration::from_millis(200)))
            .unwrap();
        let client = Client {
            stream: Mutex::new(client_side),
                ahead: Mutex::new(Vec::new()), reason: Mutex::new(None),
            path: std::path::PathBuf::from("/pair"),
        };
        let started = std::time::Instant::now();
        let outcome: Result<(), String> = client.request(
            &ClientMessage::Status {
                session_id: "s_none".into(),
            },
            |_| None,
        );
        let err = outcome.expect_err("a silent daemon must not look like a successful call");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "it waited"
        );
        assert!(err.contains("did not answer"), "{err}");
        assert!(
            !err.contains("closed the connection"),
            "a timeout was reported as a close: {err}"
        );
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[derive(Clone, Default)]
    struct Keyboard(Arc<(Mutex<Vec<u8>>, std::sync::Condvar)>);

    impl Keyboard {
        fn type_in(&self, bytes: &[u8]) {
            let (queue, ready) = &*self.0;
            queue
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .extend_from_slice(bytes);
            ready.notify_all();
        }
    }

    impl Read for Keyboard {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let (queue, ready) = &*self.0;
            let mut queue = queue.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if !queue.is_empty() {
                    let take = queue.len().min(buf.len());
                    buf[..take].copy_from_slice(&queue[..take]);
                    queue.drain(..take);
                    return Ok(take);
                }
                let (next, _) = ready
                    .wait_timeout(queue, Duration::from_millis(100))
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                queue = next;
            }
        }
    }

    #[derive(Clone, Default)]
    struct Painted(Arc<Mutex<Vec<u8>>>);

    impl Painted {
        fn text(&self) -> String {
            String::from_utf8_lossy(&self.0.lock().unwrap_or_else(|e| e.into_inner())).to_string()
        }
    }

    impl Write for Painted {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn wait_for<F: Fn() -> bool>(predicate: F, what: &str) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if predicate() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out waiting for {what}");
    }

    #[test]
    fn attaching_paints_the_session_and_typing_reaches_it() {
        let rig = rig("attach");
        let id = rig
            .registry
            .start(&rig.dir.join("proj").display().to_string(), None, None)
            .unwrap();

        let keyboard = Keyboard::default();
        let screen = Painted::default();
        let mut screen_handle = screen.clone();
        let client = Arc::clone(&rig.client);
        let attach_id = id.clone();
        let typed = keyboard.clone();
        let joined = std::thread::spawn(move || {
            attach(client, &attach_id, (typed, true), &mut screen_handle, (100, 30), false)
        });

        wait_for(|| screen.text().contains("RESOLUTE"), "the header to paint");
        keyboard.type_in(b"/end\r");

        let reason = joined.join().unwrap().unwrap().reason;
        assert_eq!(reason, "session ended", "{reason}");
        wait_for(|| rig.registry.list().is_empty(), "the session to finish");
    }

    fn a_daemon_that_asks(confirm: bool, needs_user_password: bool) -> String {
        let (client_side, mut daemon_side) = UnixStream::pair().unwrap();
        let client = Arc::new(Client {
            stream: Mutex::new(client_side),
                ahead: Mutex::new(Vec::new()), reason: Mutex::new(None),
            path: std::path::PathBuf::from("/pair"),
        });
        let frames = [
            ServerMessage::Attached {
                session_id: "s_asks".into(),
                role: crate::daemon::protocol::Role::Interactive,
                state: "running".into(),
            },
            ServerMessage::PermRequest { needs_user_password,
                session_id: "s_asks".into(),
                call_id: "c1".into(),
                tool: "Write".into(),
                summary: "src/auth.py".into(),
                whole: "src/auth.py".into(),
                classification: "write".into(),
                sandbox: "./src/auth.py".into(),
                grant_scope: "write:./src/*".into(),
                folder_scope: String::new(),
                facts: match confirm {
                    true => vec!["WARNING: This deletes the build tree.".into(), "Command: rm -rf build".into()],
                    false => vec![
                        "Write  src/auth.py".into(),
                        "Classified as: write".into(),
                        "Sandbox: ./src/auth.py".into(),
                        "From: plugin `notes-sync` (package tier: community)".into(),
                        "Confinement: fs=project (enforced)".into(),
                    ],
                },
                details: vec!["CLASSIFICATION BREAKDOWN".into()],
                kind: "single".into(),
                heading: String::new(),
                confirm,
            },
            ServerMessage::Closed {
                session_id: "s_asks".into(),
                state: "detached".into(),
                reason: "session detached".into(),
            },
        ];
        let written: String = frames
            .iter()
            .map(|frame| crate::daemon::protocol::encode(&frame.to_json()))
            .collect();
        daemon_side.write_all(written.as_bytes()).unwrap();
        let mut screen = Painted::default();
        attach(client, "s_asks", (Keyboard::default(), true), &mut screen, (100, 30), false).unwrap();
        crate::cli::ui::palette::strip_ansi(&screen.text())
    }

    fn keys_against_an_asking_daemon(typed: &[(u64, &[u8])]) -> Vec<serde_json::Value> {
        let (client_side, daemon_side) = UnixStream::pair().unwrap();
        let client = Arc::new(Client {
            stream: Mutex::new(client_side),
                ahead: Mutex::new(Vec::new()), reason: Mutex::new(None),
            path: std::path::PathBuf::from("/pair"),
        });
        let mut writer = daemon_side.try_clone().unwrap();
        let frames = [
            ServerMessage::Attached { session_id: "s_asks".into(), role: crate::daemon::protocol::Role::Interactive, state: "running".into() },
            ServerMessage::PermRequest { needs_user_password: false, session_id: "s_asks".into(), call_id: "c1".into(), tool: "Write".into(), summary: "src/auth.py".into(), whole: "src/auth.py".into(), classification: "write".into(), sandbox: "./src/auth.py".into(), grant_scope: "write:./src/*".into(), folder_scope: String::new(), facts: vec!["Write  src/auth.py".into()], details: Vec::new(), kind: "single".into(), heading: String::new(), confirm: false },
        ];
        let written: String = frames.iter().map(|frame| crate::daemon::protocol::encode(&frame.to_json())).collect();
        writer.write_all(written.as_bytes()).unwrap();
        let keyboard = Keyboard::default();
        let screen = Painted::default();
        let mut painted = screen.clone();
        let keys = keyboard.clone();
        let joined = std::thread::spawn(move || attach(client, "s_asks", (keys, true), &mut painted, (100, 30), false));
        wait_for(|| screen.text().contains("PERMISSION REQUIRED"), "the question to be drawn");
        let drawn = Instant::now();
        for (after_ms, bytes) in typed {
            let at = drawn + Duration::from_millis(*after_ms);
            std::thread::sleep(at.saturating_duration_since(Instant::now()));
            keyboard.type_in(bytes);
        }
        let mut sent = Vec::new();
        let mut reader = std::io::BufReader::new(daemon_side);
        let deadline = Instant::now() + Duration::from_secs(10);
        reader.get_ref().set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        while Instant::now() < deadline && !sent.iter().any(|message: &serde_json::Value| message["type"] == "perm.decide") {
            let mut line = String::new();
            if std::io::BufRead::read_line(&mut reader, &mut line).unwrap_or(0) > 0 {
                sent.extend(serde_json::from_str::<serde_json::Value>(&line));
            }
        }
        let closed = ServerMessage::Closed { session_id: "s_asks".into(), state: "detached".into(), reason: "session detached".into() };
        writer.write_all(crate::daemon::protocol::encode(&closed.to_json()).as_bytes()).unwrap();
        let _ = joined.join();
        sent
    }

    #[test]
    fn an_attached_keyboards_key_that_came_as_the_question_was_drawn_does_not_answer_it() {
        let decided = |sent: &[serde_json::Value]| sent.iter().find(|message| message["type"] == "perm.decide").map(|message| message["answer"].clone());
        let early = keys_against_an_asking_daemon(&[(10, b"y"), (450, b"n")]);
        let pasted = keys_against_an_asking_daemon(&[(400, b"\x1b[200~"), (420, b"y"), (440, b"\x1b[201~"), (600, b"n")]);
        let late = keys_against_an_asking_daemon(&[(450, b"y")]);
        let relayed = early.iter().find(|message| message["type"] == "keys").cloned();
        assert_eq!(decided(&early), Some(serde_json::json!("deny")), "a `y` typed 10 ms after the question was drawn answered it: {early:?}");
        assert!(relayed.as_ref().is_some_and(|keys| keys["typed"] == true), "the early key was not relayed as typed keys for the daemon to set aside: {early:?}");
        assert_eq!(decided(&pasted), Some(serde_json::json!("deny")), "a `y` inside a paste answered the question: {pasted:?}");
        assert_eq!(decided(&late), Some(serde_json::json!("once")), "the control: a `y` after the window did not approve: {late:?}");
    }

    #[test]
    fn an_attached_operator_is_shown_the_question_before_any_key_answers_it() {
        let asked = a_daemon_that_asks(false, false);
        for said in [
            "PERMISSION REQUIRED",
            "Write  src/auth.py",
            "Classified as: write",
            "Sandbox: ./src/auth.py",
            "y   Allow once",
            "N   Deny (default)",
            "s   Allow for this session (write:./src/*)",
            "From: plugin `notes-sync` (package tier: community)",
            "Confinement: fs=project (enforced)",
        ] {
            assert!(asked.contains(said), "the attached screen never showed `{said}`:\n{asked}");
        }
        assert!(
            asked.contains("d   What decided this, and what the tool declares"),
            "the attached screen holds details behind the question and never offers them:\n{asked}"
        );

        let typed_back = a_daemon_that_asks(true, false);
        for said in [
            "CATASTROPHIC RISK",
            "Command: rm -rf build",
            crate::sandbox::catastrophic::CONFIRM_INSTRUCTION,
            "Enter alone denies it.",
        ] {
            assert!(typed_back.contains(said), "the attached screen never showed `{said}`:\n{typed_back}");
        }
        assert!(!typed_back.contains("y   Grant once") && !typed_back.contains("y   Allow once"), "{typed_back}");
        let password = a_daemon_that_asks(true, true);
        assert!(password.contains("Re-enter the user password"),"{password}");
        assert!(!password.contains(crate::sandbox::catastrophic::CONFIRM_INSTRUCTION),"{password}");
    }

    #[test]
    fn attaching_to_a_terminal_session_reports_why() {
        let rig = rig("terminal");
        let keyboard = Keyboard::default();
        let mut screen = Painted::default();
        let err = attach(
            Arc::clone(&rig.client),
            "s_nothing",
            (keyboard, true),
            &mut screen,
            (80, 24),
            false,
        )
        .unwrap_err();
        assert!(err.contains("not one this daemon knows"), "{err}");
    }

    #[test]
    fn an_event_the_history_already_printed_is_not_printed_again() {
        assert!(not_yet_shown(Some(0), None), "the control: with nothing shown, the first event is new");
        assert!(not_yet_shown(Some(5), Some(4)));
        assert!(!not_yet_shown(Some(4), Some(4)), "an event the history printed was printed again");
        assert!(!not_yet_shown(Some(2), Some(4)), "an event older than the history's last was printed again");
    }

    #[test]
    fn a_decision_key_is_only_a_decision_while_a_request_is_outstanding() {
        assert_eq!(decision_key(b"y"), Some(Answer::Once));
        assert_eq!(decision_key(b"N"), Some(Answer::Deny));
        assert_eq!(decision_key(b"s"), Some(Answer::Session));
        assert_eq!(decision_key(b"f"), Some(Answer::Folder));
        assert_eq!(decision_key(b"p"), Some(Answer::Always));
        assert_eq!(decision_key(b"a"), None);
        assert_eq!(decision_key(b"d"), None);
        assert_eq!(decision_key(b"yes please"), None);
        assert_eq!(decision_key(b""), None);
    }

    #[test]
    fn the_disconnect_line_tells_the_operator_how_to_come_back() {
        let line = disconnect_notice("s_9f2c");
        assert!(line.contains("continues running"), "{line}");
        assert!(line.contains("resolute attach s_9f2c"), "{line}");
    }

    #[test]
    fn sessions_can_be_listed_over_the_wire() {
        let rig = rig("list");
        let id = rig
            .registry
            .start(&rig.dir.join("proj").display().to_string(), None, None)
            .unwrap();
        let rows = rig
            .client
            .request(&ClientMessage::List { all: false }, |frame| match frame {
                ServerMessage::Reply { data } => Some(Ok(data.clone())),
                _ => None,
            })
            .unwrap();
        assert_eq!(rows["sessions"][0]["session_id"], serde_json::json!(id));
        rig.registry.end(&id).unwrap();
    }

    #[test]
    fn a_daemon_that_is_not_running_says_how_to_start_it() {
        let err = Client::connect(std::path::Path::new("/nonexistent/resolute.sock")).unwrap_err();
        assert!(err.contains("Daemon not running"), "{err}");
        assert!(err.contains("resolute daemon start"), "{err}");
    }
}

#[cfg(test)]
mod typed_tests {
    use super::{Typing, typed_so_far};

    fn phrase() -> &'static str {
        crate::sandbox::catastrophic::CONFIRM_PHRASE
    }

    #[test]
    fn a_line_is_gathered_until_enter() {
        let mut held = String::new();
        let (opening, rest) = phrase().split_at(3);
        assert_eq!(typed_so_far(&mut held, opening.as_bytes()), Typing::More);
        assert_eq!(typed_so_far(&mut held, rest.as_bytes()), Typing::More);
        assert_eq!(
            typed_so_far(&mut held, b"\r"),
            Typing::Done(phrase().to_string())
        );
        assert!(
            held.is_empty(),
            "the line is left behind for the next request"
        );
    }

    #[test]
    fn a_backspace_takes_a_character_off() {
        let mut held = String::new();
        typed_so_far(&mut held, b"nio");
        typed_so_far(&mut held, &[0x7f]);
        assert_eq!(
            typed_so_far(&mut held, b"\n"),
            Typing::Done("ni".to_string())
        );
    }

    #[test]
    fn an_interrupt_abandons_the_answer_rather_than_sending_it() {
        let mut held = String::new();
        typed_so_far(&mut held, phrase().as_bytes());
        assert_eq!(typed_so_far(&mut held, &[0x03]), Typing::Abandoned);
    }

    #[test]
    fn what_is_typed_reaches_the_check_the_daemon_makes() {
        let mut held = String::new();
        let loose = format!("  {}  \r", phrase().to_uppercase());
        let Typing::Done(line) = typed_so_far(&mut held, loose.as_bytes()) else {
            panic!("a line an operator would type was not gathered");
        };
        assert!(crate::sandbox::catastrophic::type_back_accepted(&line));
    }
}

#[cfg(test)]
mod unresolved_home_diagnostics {
    #[test]
    fn a_home_lookup_failure_names_the_daemon_start_repair() {
        let control = super::how_to_start_the_daemon();
        assert!(control.contains("resolute daemon start"));
        let why = "Account lookup unavailable. The operator sets HOME or repairs getent before retrying.";
        let result = crate::storage::with_operator_lookup_failure(why, || std::panic::catch_unwind(super::how_to_start_the_daemon));
        assert!(result.expect("daemon discovery unwound").contains(why));
        let root = crate::storage::scratch::root().join(format!("client-held-{}", crate::session::live::new_id()));
        let _held = crate::storage::Layout::hold_for_this_thread(&root);
        let held = crate::storage::with_operator_lookup_failure(why, super::how_to_start_the_daemon);
        assert!(held.contains("resolute daemon start"));
    }
}
