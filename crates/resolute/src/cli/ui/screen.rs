use std::io::{self, Read, Write};

use super::input::{Buffer, Decoder, Key};
use super::palette::{LINEN, PATRIOT_RED, Paint};
use super::statusbar::{Menu, MenuEffect, MenuKey, Readouts};
use super::term::{self, RawMode, Size, Tty};
use super::{errorblock, firework, header, input, layout, markdown, paste, permission, statusbar};

pub enum Revoked {
    Grant(String),
    Rebel,
    RebelOfTheParent,
    RebelOn(std::sync::mpsc::Sender<Result<String, String>>),
    Configuration(Box<crate::config::authority::Authority>),
}

pub struct Revocation {
    pub what: Revoked,
    pub operator: String,
    pub completed: Option<std::sync::mpsc::Sender<Result<(), String>>>,
}

pub trait Io {
    fn input_operator(&self) -> String { crate::cli::operator_name() }
    fn typed_line_finished(&mut self) {}
    fn restores_early_input(&self) -> bool { false }
    fn put_back_early_input(&mut self) {}
    fn authorize_typed_line(&mut self, _text: &str, _menu: &Menu, _modes: &[crate::modes::package::ModePackage], _more_keys: bool) -> Result<(), String> { Ok(()) }

    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize>;
    fn write(&mut self, bytes: &[u8]) -> io::Result<()>;
    fn write_transient(&mut self, bytes: &[u8]) -> io::Result<()> { self.write(bytes) }
    fn write_layout(&mut self, logical: &[u8], rendered: &[u8]) -> io::Result<()> {
        let terminal = self.changing_tty().unwrap_or_else(|| self.tty()).is_interactive();
        self.write(if terminal { rendered } else { logical })
    }
    fn changing_tty(&self) -> Option<Tty> { None }
    fn streams_text(&self) -> bool { false }
    fn write_plain(&mut self, _: &[u8]) -> io::Result<()> { Ok(()) }
    fn terminal_preamble(&mut self, _: &[u8]) {}
    fn flush(&mut self) -> io::Result<()>;
    fn size(&self) -> Size;
    fn tty(&self) -> Tty {
        Tty::detect()
    }
    fn has_operator(&self) -> bool {
        true
    }

    fn an_editor_reaches_the_operator(&self) -> bool {
        true
    }

    fn reads_a_keyboard(&self) -> bool {
        true
    }

    fn screen_is_read(&self) -> bool {
        true
    }

    fn aside(&mut self, text: &str) -> io::Result<()> {
        self.write(text.as_bytes())
    }

    fn streamed_text(&mut self, _text: &str, _reset: bool) {}
    fn said_to_the_operator(&mut self, _plain: &str) {}
    fn said_with_kind(&mut self, plain: &str, _kind: Option<&str>) { self.said_to_the_operator(plain); }

    fn ctrl_c_stops_the_turn(&mut self, _on: bool) {}

    fn observe_turn_outcome(&mut self, _failed: bool, _backend_unreached: bool) {}

    fn readouts(&mut self, _readouts: &Readouts) {}

    fn authorize_answer(&mut self, _more_keys: bool) -> bool { true }
    fn answer_needs(&mut self, _level: crate::daemon::levels::Level) {}
    fn asking(&mut self, _waiting: bool) {}

    fn asking_for_a_secret(&mut self, _secret: bool) {}

    fn poll(&mut self, timeout_ms: u64) -> bool;

    fn typed_before_the_question(&mut self) -> Vec<u8> {
        Vec::new()
    }

    fn answer_arming(&self) -> std::time::Duration {
        std::time::Duration::ZERO
    }

    fn last_read_was_typed(&self) -> bool {
        true
    }

    fn take_external(&mut self) -> Option<crate::mcp::ExternalCall> {
        None
    }

    fn has_revocations(&self) -> bool { false }
    fn at_the_prompt(&mut self, _waiting: bool) {}
    fn take_a_canary_report(&mut self) -> bool { false }
    fn take_a_chat(&mut self) -> Option<ChatHeard> { None }
    fn refuse_the_chat(&mut self, _why: &str) {}
    fn input_is_queued(&self) -> bool { false }

    fn settle_control(&mut self, _call_id: &str, _payload: serde_json::Value) {}

    fn limit_relay_result(&mut self, _call_id: &str, _bytes: usize) {}

    fn take_revocations(&mut self) -> Vec<Revocation> {
        Vec::new()
    }
}

pub const ESCAPE_TIMEOUT_MS: u64 = 50;

const DEADLINE_POLL: std::time::Duration = std::time::Duration::from_millis(200);

const AN_IO_THAT_DOES_NOT_WAIT: u32 = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bounded {
    Line(String),
    Canceled,
    Closed,
    TimedOut,
}

pub struct Terminal {
    stdin: io::Stdin,
    stdout: io::Stdout,
    _raw: Option<RawMode>,
    in_a_turn: bool,
}

impl Terminal {
    pub fn acquire() -> Terminal {
        use std::os::fd::AsRawFd;
        let stdin = io::stdin();
        let raw = RawMode::enable(stdin.as_raw_fd());
        Terminal {
            stdin,
            stdout: io::stdout(),
            _raw: raw,
            in_a_turn: false,
        }
    }
}

impl Terminal {
    fn keys_arrive_as_keys<R>(&mut self, then: impl FnOnce(&mut Terminal) -> R) -> R {
        let signaling = self.in_a_turn && self._raw.as_ref().is_some_and(|raw| raw.ctrl_c_signals(false));
        let done = then(self);
        if signaling && let Some(raw) = &self._raw {
            raw.ctrl_c_signals(true);
        }
        done
    }
}

impl Io for Terminal {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.keys_arrive_as_keys(|terminal| terminal.stdin.read(buf))
    }

    fn ctrl_c_stops_the_turn(&mut self, on: bool) {
        self.in_a_turn = on;
        if let Some(raw) = &self._raw {
            raw.ctrl_c_signals(on);
        }
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.stdout.write_all(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stdout.flush()
    }

    fn size(&self) -> Size {
        Size::current()
    }

    fn reads_a_keyboard(&self) -> bool {
        use std::os::fd::AsRawFd;
        Tty::of_fd(self.stdin.as_raw_fd()).is_interactive()
    }

    fn poll(&mut self, timeout_ms: u64) -> bool {
        use std::os::fd::AsRawFd;
        let mut fds = libc::pollfd {
            fd: self.stdin.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        self.keys_arrive_as_keys(|_| unsafe { libc::poll(&raw mut fds, 1, timeout_ms as i32) > 0 })
    }

    fn typed_before_the_question(&mut self) -> Vec<u8> {
        let mut early = Vec::new();
        let mut chunk = [0u8; 1024];
        while early.len() < TYPED_AHEAD_KEPT && self.reads_a_keyboard() && self.poll(0) {
            match self.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(read) => early.extend_from_slice(&chunk[..read]),
            }
        }
        early
    }

    fn answer_arming(&self) -> std::time::Duration {
        arming_for(self.reads_a_keyboard())
    }
}

const TYPED_AHEAD_KEPT: usize = 64 * 1024;

pub const KEYS_TYPED_BEFORE_THE_QUESTION: &str = "What you typed before this question appeared did not answer it; it is kept for your next message.";

const KEYS_THAT_DID_NOT_WAIT_FOR_THE_QUESTION: &str = "What you pasted, or typed as this question appeared, did not answer it; it is kept for your next message. Answer with a key of its own once you have read the question.";

pub(crate) const ANSWER_ARMING: std::time::Duration = std::time::Duration::from_millis(300);

fn arming_for(keyboard: bool) -> std::time::Duration {
    match keyboard {
        true => ANSWER_ARMING,
        false => std::time::Duration::ZERO,
    }
}

struct Arming {
    armed_at: std::time::Instant,
    pasting: bool,
    set_aside: std::collections::VecDeque<Key>,
    said: bool,
}

impl Arming {
    fn after(window: std::time::Duration) -> Arming {
        Arming {
            armed_at: std::time::Instant::now() + window,
            pasting: false,
            set_aside: std::collections::VecDeque::new(),
            said: false,
        }
    }

    fn admits(&mut self, key: Key, timed: bool) -> Option<Key> {
        match key {
            Key::Interrupt | Key::EndOfFile => return Some(key),
            Key::PasteStart => self.pasting = true,
            Key::PasteEnd => self.pasting = false,
            _ if !self.pasting && (!timed || std::time::Instant::now() >= self.armed_at) => return Some(key),
            _ => {}
        }
        self.set_aside.push_back(key);
        None
    }
}

pub enum SessionIo {
    Terminal(Terminal),
    Quiet(Terminal),
}

impl SessionIo {
    pub fn acquire(json: bool) -> SessionIo {
        let terminal = Terminal::acquire();
        if json {
            SessionIo::Quiet(terminal)
        } else {
            SessionIo::Terminal(terminal)
        }
    }
}

impl Io for SessionIo {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            SessionIo::Terminal(t) | SessionIo::Quiet(t) => t.read(buf),
        }
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self {
            SessionIo::Terminal(t) => t.write(bytes),
            SessionIo::Quiet(_) => Ok(()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            SessionIo::Terminal(t) => t.flush(),
            SessionIo::Quiet(_) => Ok(()),
        }
    }

    fn size(&self) -> Size {
        match self {
            SessionIo::Terminal(t) | SessionIo::Quiet(t) => t.size(),
        }
    }

    fn tty(&self) -> Tty {
        match self {
            SessionIo::Terminal(t) => t.tty(),
            SessionIo::Quiet(_) => Tty::Piped,
        }
    }

    fn screen_is_read(&self) -> bool {
        matches!(self, SessionIo::Terminal(_))
    }

    fn reads_a_keyboard(&self) -> bool {
        match self {
            SessionIo::Terminal(t) | SessionIo::Quiet(t) => t.reads_a_keyboard(),
        }
    }

    fn aside(&mut self, text: &str) -> io::Result<()> {
        match self {
            SessionIo::Terminal(t) => t.write(text.as_bytes()),
            SessionIo::Quiet(_) => {
                use std::io::Write as _;
                let mut err = io::stderr();
                err.write_all(text.as_bytes())?;
                err.flush()
            }
        }
    }

    fn ctrl_c_stops_the_turn(&mut self, on: bool) {
        match self {
            SessionIo::Terminal(t) | SessionIo::Quiet(t) => t.ctrl_c_stops_the_turn(on),
        }
    }

    fn poll(&mut self, timeout_ms: u64) -> bool {
        match self {
            SessionIo::Terminal(t) | SessionIo::Quiet(t) => t.poll(timeout_ms),
        }
    }

    fn typed_before_the_question(&mut self) -> Vec<u8> {
        match self {
            SessionIo::Terminal(t) | SessionIo::Quiet(t) => t.typed_before_the_question(),
        }
    }

    fn answer_arming(&self) -> std::time::Duration {
        match self {
            SessionIo::Terminal(t) | SessionIo::Quiet(t) => t.answer_arming(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Turn {
    Prompt { displayed: String, expanded: String },
    Slash(String),
    Ended,
    Disconnected,
    External(Box<crate::mcp::ExternalCall>),
    Control,
    SwitchAgent { agent: String },
    CanaryReported,
    ChatArrived { ticket: u64, said: String, via: Option<crate::agents::connector::Platform> },
}

pub type ChatHeard = (u64, String, Option<crate::agents::connector::Platform>);

pub const NOT_ASKED_OF_A_PIPE: &str = "This question was not answered from piped input: a \
     permission answer is read from a pipe only when `--answers-on-stdin` says that is meant. \
     Answer it at a terminal or on the dashboard, or run again with `--answers-on-stdin`.";

pub const AN_AGENTS_QUESTION: &str = "agent_question";
pub const AN_MCP_SERVERS_QUESTION: &str = "mcp_question";
pub const AN_MCP_SERVERS_LINE: &str = "mcp";
pub const A_HOOKS_LINE: &str = "hook";

pub struct Screen<T: Io> {
    said_kind: Option<&'static str>,
    display_context: crate::cli::display_redaction::DisplayContext,
    io: T,
    installed_modes: Vec<crate::modes::package::ModePackage>,
    writes: u64,
    calls_drawn_at: Option<u64>,
    refusals_said: Vec<String>,
    streamed: String,
    streamed_to_terminal: usize,
    pub menu: Menu,
    pub readouts: Readouts,
    pub paint: Paint,
    pub tty: Tty,
    pub thresholds: paste::Thresholds,
    pub markdown: markdown::Options,
    pub data_root: std::path::PathBuf,
    decoder: Decoder,
    typed_ahead: std::collections::VecDeque<Key>,
    set_aside_unsaid: bool,
    buffer: Buffer,
    pastes: usize,
    held_pastes: Vec<paste::Collapsed>,
    pasting: Option<String>,
    panel_lines: usize,
    input_closed: bool,
    paste_on: bool,
    answers_wanted_by: Option<std::time::Instant>,
    answer_time_ran_out: bool,
    pub answers_from_a_pipe: bool,
    pub question_window: Option<std::time::Duration>,
    time_spent_asking: std::time::Duration,
    asking: Option<(usize, std::time::Instant)>,
    idle_question: Option<crate::session::idle::Paused>,
}

impl<T: Io> Drop for Screen<T> {
    fn drop(&mut self) {
        if self.paste_on && self.tty_now().is_interactive() {
            let _ = self.io.write_transient(term::ansi::BRACKETED_PASTE_OFF.as_bytes());
            let _ = self.io.flush();
        }
    }
}

impl<T: Io> Screen<T> {
    fn tty_now(&self) -> Tty { self.io.changing_tty().unwrap_or(self.tty) }

    fn write_transient(&mut self, text: &str) -> io::Result<()> {
        self.writes += 1;
        let text = if self.tty_now().is_interactive() { term::crlf(text) } else { text.to_string() };
        self.io.write_transient(text.as_bytes())?;
        self.io.flush()
    }

    pub fn input_operator(&self) -> String { self.io.input_operator() }
    pub fn input_is_waiting(&self) -> bool {
        self.io.input_is_queued()
    }

    pub fn reread_display_secrets(
        &mut self,
        cwd: &std::path::Path,
        layout: &crate::storage::Layout,
    ) {
        self.display_context.reread(cwd, layout);
    }

    pub fn settle_control(&mut self, call_id: &str, payload: serde_json::Value) {
        self.io.settle_control(call_id, payload);
    }

    pub fn limit_relay_result(&mut self, call_id: &str, bytes: usize) {
        self.io.limit_relay_result(call_id, bytes);
    }

    pub fn at(io: T, menu: Menu, readouts: Readouts, paint: Paint, data_root: std::path::PathBuf) -> Screen<T> {
        let width = io.size().width;
        let tty = io.tty();
        Screen {
            said_kind: None,
            display_context: crate::cli::display_redaction::capture_display_context(),
            io,
            installed_modes: Vec::new(),
            menu,
            readouts,
            paint,
            tty,
            thresholds: paste::Thresholds::default(),
            markdown: markdown::Options::new(width, paint),
            data_root,
            decoder: Decoder::new(),
            typed_ahead: std::collections::VecDeque::new(),
            set_aside_unsaid: false,
            writes: 0,
            calls_drawn_at: None,
            refusals_said: Vec::new(),
            streamed: String::new(),
            streamed_to_terminal: 0,
            buffer: Buffer::new(),
            pastes: 0,
            held_pastes: Vec::new(),
            pasting: None,
            panel_lines: 0,
            input_closed: false,
            paste_on: false,
            answers_wanted_by: None,
            answer_time_ran_out: false,
            answers_from_a_pipe: true,
            question_window: None,
            time_spent_asking: std::time::Duration::ZERO,
            asking: None,
            idle_question: None,
        }
    }

    pub fn answers_wanted_by(&mut self, by: Option<std::time::Instant>) -> Option<std::time::Instant> {
        self.answer_time_ran_out = false;
        std::mem::replace(&mut self.answers_wanted_by, by)
    }

    pub fn answer_time_ran_out(&self) -> bool {
        self.answer_time_ran_out
    }

    fn begin_question(&mut self) {
        self.asking = Some(match self.asking {
            Some((depth, started)) => (depth + 1, started),
            None => {
                let now = std::time::Instant::now();
                self.answer_time_ran_out = false;
                self.idle_question = self.has_operator().then(|| crate::session::idle::pause_for_operator(true));
                self.answers_wanted_by = self.question_window.map(|window| now + window);
                (1, now)
            }
        });
    }

    fn end_question(&mut self) {
        self.asking = match self.asking {
            Some((1, started)) => {
                self.time_spent_asking += started.elapsed();
                self.idle_question.take();
                None
            }
            Some((depth, started)) => Some((depth - 1, started)),
            None => None,
        };
    }

    pub fn note_time_spent_asking(&mut self, waited: std::time::Duration) {
        self.time_spent_asking += waited;
    }

    pub fn take_time_spent_asking(&mut self) -> std::time::Duration {
        std::mem::take(&mut self.time_spent_asking)
    }

    fn read_an_answer(&mut self, bytes: &mut [u8], by: Option<std::time::Instant>) -> io::Result<Option<usize>> {
        let mut did_not_wait = 0;
        loop {
            if self.asking.is_some() {
                match (self.has_operator(), self.idle_question.is_some()) {
                    (true, false) => self.idle_question = Some(crate::session::idle::pause_for_operator(true)),
                    (false, true) => { self.idle_question.take(); },
                    _ => {}
                }
            }
            if crate::session::idle::canceled() { self.answer_time_ran_out = true; return Ok(None); }
            let until = by.into_iter().chain(crate::session::idle::deadline()).min();
            let left = until.map(|until| until.saturating_duration_since(std::time::Instant::now()));
            if left.is_some_and(|left| left.is_zero()) {
                self.answer_time_ran_out = true;
                return Ok(None);
            }
            if until.is_none() && self.asking.is_none() { break; }
            let asked = (left.unwrap_or(DEADLINE_POLL).min(DEADLINE_POLL).as_millis() as u64).max(1);
            let polled = std::time::Instant::now();
            if self.io.poll(asked) { break; }
            did_not_wait = if polled.elapsed() < std::time::Duration::from_millis(asked) / 2 { did_not_wait + 1 } else { 0 };
            if did_not_wait >= AN_IO_THAT_DOES_NOT_WAIT { break; }
        }
        self.io.read(bytes).map(Some)
    }

    pub fn input_closed(&self) -> bool {
        self.input_closed
    }

    pub fn has_operator(&self) -> bool {
        self.io.has_operator()
    }

    pub fn a_canary_report_was_heard(&mut self) {
        self.io.take_a_canary_report();
    }

    pub fn publish_turn_outcome(&mut self, failed: bool, backend_unreached: bool) {
        self.io.observe_turn_outcome(failed, backend_unreached);
    }

    pub fn let_ctrl_c_stop_the_turn(&mut self, on: bool) {
        self.io.ctrl_c_stops_the_turn(on);
    }

    pub fn width(&self) -> usize {
        self.io.size().width
    }

    pub fn write(&mut self, text: &str) -> io::Result<()> {
        self.writes += 1;
        let bytes = if self.tty_now().is_interactive() {
            term::crlf(text)
        } else if self.io.changing_tty().is_some() {
            super::palette::strip_ansi(&term::crlf(text))
        } else {
            text.to_string()
        };
        self.io.write(bytes.as_bytes())?;
        self.io.flush()
    }

    fn write_layout(&mut self, logical: &str, rendered: &str) -> io::Result<()> {
        if self.io.changing_tty().is_none() {
            return self.write(if self.tty_now().is_interactive() { rendered } else { logical });
        }
        self.writes += 1;
        self.io.write_layout(term::crlf(logical).as_bytes(), term::crlf(rendered).as_bytes())?;
        self.io.flush()
    }

    fn write_lines(&mut self, lines: &[String]) -> io::Result<()> {
        let joined = lines.join("\n");
        self.write(&format!("{joined}\n"))
    }

    pub fn draw_header(&mut self, version: &str) -> io::Result<()> {
        let width = self.width();
        self.paste_on = true;
        self.remember_terminal_field();
        if self.tty_now().is_interactive() {
            self.write_transient(term::ansi::CLEAR_SCREEN)?;
            self.write_transient(term::ansi::BRACKETED_PASTE_ON)?;
            self.paste_on = true;
        }
        let lines = header::render(version, width, self.paint);
        self.write_lines(&lines)?;
        if let Some(agent) = self.menu.agents.get(self.menu.agent) {
            let name = self.display_context.in_display_context(|| crate::cli::display_redaction::redacted_where_it_can_be(&agent.name));
            let plain = format!("Agent {}\n", super::sanitize::for_display(&name));
            self.write_layout(&plain, "")?;
        }
        Ok(())
    }

    fn rendered_statusbar(&self, width: usize) -> statusbar::Bar {
        self.display_context.in_display_context(|| {
            let mut menu = self.menu.clone();
            for agent in &mut menu.agents {
                agent.name = crate::cli::display_redaction::redacted_where_it_can_be(&agent.name);
            }
            statusbar::render(&menu, &self.readouts, width, self.paint)
        })
    }

    fn remember_terminal_field(&mut self) {
        let width = self.width();
        let bar = self.rendered_statusbar(width);
        let mut lines = bar.lines;
        lines.extend(bar.panel);
        lines.push(input::field_rule(width, self.paint));
        let output = format!("{}{}\n{}", term::ansi::BRACKETED_PASTE_ON, lines.join("\n"), input::redraw_line(&self.buffer, self.paint, None));
        self.io.terminal_preamble(term::crlf(&output).as_bytes());
    }

    fn draw_field(&mut self) -> io::Result<()> {
        self.io.readouts(&self.readouts);
        self.remember_terminal_field();
        if !self.tty_now().is_interactive() {
            return Ok(());
        }
        let width = self.width();
        let bar = self.rendered_statusbar(width);
        let mut lines = bar.lines.clone();
        lines.extend(bar.panel.iter().cloned());
        self.panel_lines = bar.panel.len();
        lines.push(input::field_rule(width, self.paint));
        self.write_transient(&format!("{}\n", lines.join("\n")))?;
        let prompt = self.paint.wrap(PATRIOT_RED, input::PROMPT);
        self.write_transient(&prompt)
    }

    pub fn tell_the_readouts(&mut self) {
        self.io.readouts(&self.readouts);
    }

    fn redraw_bar(&mut self) -> io::Result<()> {
        self.io.readouts(&self.readouts);
        self.remember_terminal_field();
        let width = self.width();
        let bar = self.rendered_statusbar(width);
        let drawn = 4 + self.panel_lines;
        let mut out = term::ansi::up(drawn);
        for _ in 0..drawn {
            out.push_str(term::ansi::COLUMN_ZERO);
            out.push_str(term::ansi::CLEAR_TO_EOL);
            out.push('\n');
        }
        out.push_str(term::ansi::COLUMN_ZERO);
        out.push_str(term::ansi::CLEAR_TO_EOL);
        out.push_str(&term::ansi::up(drawn));
        for line in bar
            .lines
            .iter()
            .chain(bar.panel.iter())
            .chain(std::iter::once(&input::field_rule(width, self.paint)))
        {
            out.push_str(term::ansi::COLUMN_ZERO);
            out.push_str(line);
            out.push('\n');
        }
        out.push_str(term::ansi::COLUMN_ZERO);
        self.panel_lines = bar.panel.len();
        self.write_transient(&out)?;
        self.redraw_input()
    }

    fn redraw_input(&mut self) -> io::Result<()> {
        self.remember_terminal_field();
        if !self.tty_now().is_interactive() {
            return Ok(());
        }
        let line = input::redraw_line(&self.buffer, self.paint, None);
        self.write_transient(&line)
    }

    pub(crate) fn use_installed_modes(&mut self, modes: &[crate::modes::package::ModePackage]) { self.installed_modes = modes.to_vec(); }

    pub fn require_answers_at(&mut self, level: crate::daemon::levels::Level) { self.io.answer_needs(level); }

    pub fn read_turn(&mut self) -> io::Result<Turn> {
        self.io.at_the_prompt(true);
        let turn = self.read_a_turn_at_the_prompt();
        self.io.at_the_prompt(false);
        turn
    }

    fn read_a_turn_at_the_prompt(&mut self) -> io::Result<Turn> {
        self.require_answers_at(crate::daemon::levels::Level::Write);
        self.draw_field()?;
        while let Some(key) = self.typed_ahead.pop_front() {
            if let Some(turn) = self.handle(&key)? {
                return Ok(turn);
            }
        }
        let mut bytes = [0u8; 1024];
        loop {
            let read = match self.io.read(&mut bytes) {
                Ok(read) => read,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {
                    if self.io.has_revocations() { return Ok(Turn::Control); }
                    if self.io.take_a_canary_report() { return Ok(Turn::CanaryReported); }
                    if let Some((ticket, said, via)) = self.io.take_a_chat() { return Ok(Turn::ChatArrived { ticket, said, via }); }
                    match self.io.take_external() {
                        Some(call) => return Ok(Turn::External(Box::new(call))),
                        None => continue,
                    }
                }
                Err(err) => return Err(err),
            };
            if read == 0 {
                return Ok(if self.buffer.is_empty() {
                    Turn::Disconnected
                } else {
                    self.finish_turn()?
                });
            }
            self.typed_ahead.extend(self.decoder.feed(&bytes[..read]));
            while let Some(key) = self.typed_ahead.pop_front() {
                if let Some(turn) = self.handle(&key)? {
                    return Ok(turn);
                }
            }
            if self.decoder.is_pending()
                && !self.io.poll(ESCAPE_TIMEOUT_MS)
                && let Some(key) = self.decoder.flush_escape()
                && let Some(turn) = self.handle(&key)?
            {
                return Ok(turn);
            }
        }
    }

    fn handle(&mut self, key: &Key) -> io::Result<Option<Turn>> {
        if let Some(pending) = &mut self.pasting {
            match key {
                Key::PasteEnd => {
                    let content = self.pasting.take().unwrap_or_default();
                    self.absorb_paste(&content)?;
                    self.redraw_input()?;
                }
                Key::Char(ch) => pending.push(*ch),
                Key::Enter => pending.push('\n'),
                Key::Tab => pending.push('\t'),
                Key::Interrupt | Key::EndOfFile => {
                    let content = self.pasting.take().unwrap_or_default();
                    self.absorb_paste(&content)?;
                    self.redraw_input()?;
                    return Ok(Some(Turn::Disconnected));
                }
                _ => {}
            }
            return Ok(None);
        }

        match key {
            Key::PasteStart => {
                self.pasting = Some(String::new());
                Ok(None)
            }
            Key::Interrupt | Key::EndOfFile => Ok(Some(Turn::Disconnected)),
            Key::Alt('m') | Key::Alt('M') => {
                self.apply_menu(MenuKey::Toggle)?;
                Ok(None)
            }
            Key::Enter if !self.menu.focused => Ok(Some(self.finish_turn()?)),
            Key::Enter => {
                let switch = self.menu.agent_switch();
                if let Some(command) = self.apply_menu(MenuKey::Enter)? {
                    return Ok(Some(Turn::Slash(command)));
                }
                match switch {
                    Some(agent) => Ok(Some(Turn::SwitchAgent { agent })),
                    None => Ok(None),
                }
            }
            Key::Escape if self.menu.focused => {
                self.apply_menu(MenuKey::Escape)?;
                Ok(None)
            }
            Key::Up | Key::Down | Key::Left | Key::Right if self.menu.focused => {
                let menu_key = match key {
                    Key::Up => MenuKey::Up,
                    Key::Down => MenuKey::Down,
                    Key::Left => MenuKey::Left,
                    _ => MenuKey::Right,
                };
                self.apply_menu(menu_key)?;
                Ok(None)
            }
            _ if self.menu.focused => Ok(None),
            other => {
                if self.buffer.key(other) {
                    self.redraw_input()?;
                }
                Ok(None)
            }
        }
    }

    fn apply_menu(&mut self, key: MenuKey) -> io::Result<Option<String>> {
        match self.menu.key(key) {
            MenuEffect::NotMine => Ok(None),
            MenuEffect::Asks(command) => {
                let more_keys = !self.buffer.is_empty() || self.pasting.is_some() || !self.typed_ahead.is_empty() || self.decoder.is_pending();
                let authorized = self.io.authorize_typed_line(&command, &self.menu, &self.installed_modes, more_keys);
                if !more_keys { self.io.typed_line_finished(); }
                match authorized {
                    Ok(()) => Ok(Some(command)),
                    Err(_) => Ok(None),
                }
            },
            MenuEffect::Redraw | MenuEffect::Refused { .. } | MenuEffect::Closed => {
                self.redraw_bar().map(|()| None)
            }
        }
    }

    fn absorb_paste(&mut self, content: &str) -> io::Result<()> {
        let current = self.buffer.text();
        let is_command = current.starts_with('/') || content.starts_with('/');
        if !is_command && self.thresholds.collapses(content) {
            self.pastes += 1;
            let stamp = timestamp();
            match paste::collapse(content, self.pastes, &self.data_root, &stamp) {
                Ok(collapsed) => {
                    self.buffer.insert_str(&collapsed.placeholder());
                    self.held_pastes.push(collapsed);
                    return Ok(());
                }
                Err(_) => self.pastes -= 1,
            }
        }
        self.buffer.insert_str(content);
        Ok(())
    }

    fn finish_turn(&mut self) -> io::Result<Turn> {
        let held_pastes = std::mem::take(&mut self.held_pastes);
        let displayed = self.buffer.text();
        self.buffer.clear();
        let width = self.width();

        if self.tty_now().is_interactive() {
            self.write_transient("\n")?;
            self.write_transient(&input::field_rule(width, self.paint))?;
            self.write_transient("\n")?;
            self.write_transient(&input::erase_field())?;
        }

        let trimmed = displayed.trim();
        let authorized = self.io.authorize_typed_line(trimmed, &self.menu, &self.installed_modes, !self.typed_ahead.is_empty() || self.decoder.is_pending());
        self.io.typed_line_finished();
        if authorized.is_err() { return Ok(Turn::Control); }
        if trimmed.is_empty() {
            return Ok(Turn::Prompt {
                displayed: String::new(),
                expanded: String::new(),
            });
        }
        if trimmed == "/end" {
            return Ok(Turn::Ended);
        }

        let redacted = self.display_context.in_display_context(|| crate::cli::display_redaction::redacted_where_it_can_be(trimmed));
        let shown = super::sanitize::for_display(&redacted);
        let lines: Vec<String> = layout::wrap_right(&shown, width)
            .into_iter()
            .map(|l| self.paint.wrap(PATRIOT_RED, &l))
            .collect();
        let logical = format!("{shown}\n");
        let rendered = format!("{}\n", lines.join("\n"));
        self.write_layout(&logical, &rendered)?;
        self.write("\n")?;

        if trimmed.starts_with('/') {
            return Ok(Turn::Slash(trimmed.to_string()));
        }
        Ok(Turn::Prompt {
            displayed: trimmed.to_string(),
            expanded: paste::expand(trimmed, &held_pastes),
        })
    }

    pub fn start_thinking(&mut self, seed: u64) -> io::Result<firework::Show> {
        let width = self.width();
        if self.tty_now().is_interactive() {
            self.write_transient(&firework::Show::reserve())?;
        }
        Ok(firework::Show::new(width, seed))
    }

    pub fn thinking_frame(&mut self, show: &mut firework::Show) -> io::Result<()> {
        if !self.tty_now().is_interactive() {
            return Ok(());
        }
        let grid = show.step();
        let lines = show.render(&grid, self.paint);
        let mut out = term::ansi::up(firework::Show::HEIGHT);
        for line in lines {
            out.push_str(term::ansi::COLUMN_ZERO);
            out.push_str(term::ansi::CLEAR_TO_EOL);
            out.push_str(&line);
            out.push('\n');
        }
        self.write_transient(&out)
    }

    pub fn stop_thinking(&mut self) -> io::Result<()> {
        if !self.tty_now().is_interactive() {
            return Ok(());
        }
        self.write_transient(&firework::Show::clear())
    }

    pub fn take_revocations(&mut self) -> Vec<Revocation> {
        self.io.take_revocations()
    }

    pub fn insert_at_cursor(&mut self, text: &str) -> io::Result<()> {
        self.buffer.insert_str(text);
        self.redraw_input()
    }

    pub fn typed(&self) -> String {
        self.buffer.text()
    }

    pub fn tell_the_chat_it_was_not_run(&mut self, why: &str) {
        self.io.refuse_the_chat(why);
    }

    pub fn notice(&mut self, text: &str) -> io::Result<()> {
        let redacted = self
            .display_context
            .in_display_context(|| crate::cli::display_redaction::redacted_where_it_can_be(text));
        let plain = super::sanitize::strip_control(&redacted);
        let line = self
            .paint
            .wrap(super::palette::DIM_LINEN, &format!("  {plain}"));
        self.show_the_operator(&[line], &plain)
    }

    pub fn notice_kind(&mut self, text: &str, kind: &'static str) -> io::Result<()> {
        let plain = super::sanitize::strip_control(&self.display_context.in_display_context(|| crate::cli::display_redaction::redacted_where_it_can_be(text)));
        let line = self.paint.wrap(super::palette::DIM_LINEN, &format!("  {plain}"));
        self.show_the_operator_kind(&[line], &plain, Some(kind))
    }

    fn show_the_operator(&mut self, painted: &[String], plain: &str) -> io::Result<()> {
        self.show_the_operator_kind(painted, plain, None)
    }

    fn show_the_operator_kind(&mut self, painted: &[String], plain: &str, kind: Option<&str>) -> io::Result<()> {
        self.io.said_with_kind(plain, kind);
        if self.io.screen_is_read() {
            return self.write_lines(painted);
        }
        self.io.aside(&format!("{plain}\n"))
    }

    pub fn io(&self) -> &T {
        &self.io
    }

    #[cfg(test)]
    pub fn io_mut(&mut self) -> &mut T {
        &mut self.io
    }

    pub fn streams_words(&self) -> bool {
        self.tty_now().is_interactive() || self.io.streams_text() || !self.streamed.is_empty()
    }

    pub fn stream_words(&mut self, words: &str) -> io::Result<()> {
        if !self.streams_words() || words.is_empty() {
            return Ok(());
        }
        let shown = super::sanitize::for_display(words);
        self.streamed.push_str(&shown);
        self.io.streamed_text(&shown, false);
        if !self.tty_now().is_interactive() { return Ok(()); }
        let shown = self.streamed[self.streamed_to_terminal..].to_string();
        self.streamed_to_terminal = self.streamed.len();
        self.write_transient(&shown)
    }

    pub fn take_back_the_stream(&mut self) -> io::Result<()> {
        if self.streamed.is_empty() {
            return Ok(());
        }
        let width = self.width().max(1);
        let rendered = self.streamed_to_terminal;
        let rows: usize = self.streamed[..rendered]
            .split('\n')
            .map(|line| super::palette::visible_width(line).max(1).div_ceil(width))
            .sum();
        self.streamed.clear();
        self.streamed_to_terminal = 0;
        self.io.streamed_text("", true);
        if rendered == 0 { return Ok(()); }
        let mut out = String::from(term::ansi::COLUMN_ZERO);
        out.push_str(&term::ansi::up(rows.saturating_sub(1)));
        out.push_str(term::ansi::CLEAR_BELOW);
        self.write_transient(&out)
    }

    pub fn keep_the_stream(&mut self) -> io::Result<()> {
        if self.streamed.is_empty() {
            return Ok(());
        }
        let previewed = self.streamed_to_terminal > 0;
        if previewed {
            let plain = format!("{}{}", self.streamed, if self.streamed.ends_with('\n') { "" } else { "\n" });
            self.io.write_plain(term::crlf(&plain).as_bytes())?;
        }
        let ends_a_line = self.streamed.ends_with('\n');
        let unshown = self.streamed[self.streamed_to_terminal..].to_string();
        self.streamed.clear();
        self.streamed_to_terminal = 0;
        self.io.streamed_text("", true);
        if !unshown.is_empty() {
            if previewed { self.write_transient(&unshown)?; } else { self.write(&unshown)?; }
        }
        match ends_a_line {
            true => Ok(()),
            false if previewed => self.write_transient("\n"),
            false => self.write("\n"),
        }
    }

    pub fn agent_response(&mut self, text: &str) -> io::Result<()> {
        self.markdown.width = self.width();
        self.markdown.paint = self.paint;
        let redacted = self.display_context.in_display_context(|| crate::cli::display_redaction::redacted_where_it_can_be(text));
        let logical = super::sanitize::for_display(&redacted);
        let lines = markdown::render(&logical, &self.markdown);
        let rendered = format!("{}\n", lines.join("\n"));
        let logical = format!("{logical}\n");
        self.write_layout(&logical, &rendered)
    }

    pub fn tool_calls(&mut self, calls: &[super::toolcall::Call]) -> io::Result<()> {
        let lines = super::toolcall::parallel(calls, self.paint);
        let width = self.width().max(1);
        let one_row_each = lines.iter().all(|line| super::palette::visible_width(line) < width);
        self.write_lines(&lines)?;
        self.calls_drawn_at = one_row_each.then_some(self.writes);
        self.refusals_said.clear();
        Ok(())
    }

    pub fn refusal_said(&mut self, call_id: &str) {
        self.refusals_said.push(call_id.to_owned());
    }

    fn a_refusal_already_said(&self, calls: &[super::toolcall::Call], call: &super::toolcall::Call) -> bool {
        !call.id.is_empty() && self.refusals_said.contains(&call.id) && calls.iter().filter(|other| other.id == call.id).count() == 1
    }

    pub fn tool_calls_done(
        &mut self,
        calls: &[super::toolcall::Call],
        outcomes: &[super::toolcall::Outcome],
    ) -> io::Result<()> {
        let shown = calls.len().min(super::toolcall::PARALLEL_CAP);
        let drawn = shown + usize::from(calls.len() > super::toolcall::PARALLEL_CAP);
        if drawn == 0 {
            return Ok(());
        }
        let untouched_since_drawn = self.calls_drawn_at.take() == Some(self.writes);
        if !self.tty_now().is_interactive() || !untouched_since_drawn {
            return self.tool_calls_appended(calls, outcomes, shown);
        }

        let mut out = term::ansi::up(drawn);
        for (index, call) in calls.iter().take(shown).enumerate() {
            let outcome = outcomes
                .get(index)
                .cloned()
                .unwrap_or(super::toolcall::Outcome::Running);
            out.push_str(term::ansi::COLUMN_ZERO);
            out.push_str(term::ansi::CLEAR_TO_EOL);
            out.push_str(&super::toolcall::line(call, &outcome, self.paint));
            out.push_str("\r\n");
        }
        if calls.len() > shown {
            out.push_str(term::ansi::COLUMN_ZERO);
            out.push_str(term::ansi::CLEAR_TO_EOL);
            out.push_str("\r\n");
        }
        self.write_transient(&out)?;
        self.io.write_plain(term::crlf(&out).as_bytes())?;

        let width = self.width();
        for (index, call) in calls.iter().take(shown).enumerate() {
            if let Some(super::toolcall::Outcome::Failed { error, .. }) = outcomes.get(index)
                && !self.a_refusal_already_said(calls, call)
            {
                let lines = super::toolcall::error(call, error, width, self.paint);
                self.write_lines(&lines)?;
            }
        }
        Ok(())
    }

    fn tool_calls_appended(
        &mut self,
        calls: &[super::toolcall::Call],
        outcomes: &[super::toolcall::Outcome],
        shown: usize,
    ) -> io::Result<()> {
        let width = self.width();
        let mut lines = Vec::new();
        for (index, call) in calls.iter().take(shown).enumerate() {
            let Some(outcome) = outcomes.get(index) else {
                continue;
            };
            lines.push(super::toolcall::line(call, outcome, self.paint));
            if let super::toolcall::Outcome::Failed { error, .. } = outcome
                && !self.a_refusal_already_said(calls, call)
            {
                lines.extend(super::toolcall::error(call, error, width, self.paint));
            }
        }
        if lines.is_empty() {
            return Ok(());
        }
        self.write_lines(&lines)
    }

    pub fn error(&mut self, message: &str) -> io::Result<()> {
        self.error_kind(message, None)
    }

    pub fn error_kind(&mut self, message: &str, kind: Option<&str>) -> io::Result<()> {
        let width = self.width();
        let redacted = self
            .display_context
            .in_display_context(|| crate::cli::display_redaction::redacted_where_it_can_be(message));
        let plain = super::sanitize::strip_control(&errorblock::label(&redacted));
        let lines = errorblock::render(&plain, width, self.paint);
        self.show_the_operator_kind(&lines, &plain, kind)
    }

    fn set_aside_what_was_typed(&mut self) -> Option<std::collections::VecDeque<Key>> {
        if !self.io.reads_a_keyboard() {
            return None;
        }
        let mut held = std::mem::take(&mut self.typed_ahead);
        let early = self.io.typed_before_the_question();
        if !self.io.restores_early_input() { held.extend(self.decoder.feed(&early)); }
        self.set_aside_unsaid = !held.is_empty() || !early.is_empty();
        Some(held)
    }

    fn put_back_what_was_typed(&mut self, held: Option<std::collections::VecDeque<Key>>) {
        self.io.put_back_early_input();
        self.set_aside_unsaid = false;
        if let Some(mut held) = held {
            held.extend(std::mem::take(&mut self.typed_ahead));
            self.typed_ahead = held;
        }
    }

    fn say_what_was_set_aside(&mut self) -> io::Result<()> {
        if std::mem::take(&mut self.set_aside_unsaid) {
            self.notice(KEYS_TYPED_BEFORE_THE_QUESTION)?;
        }
        Ok(())
    }

    fn arming(&self) -> Arming {
        Arming::after(self.io.answer_arming())
    }

    fn admitted(&mut self, arming: &mut Arming, key: Key) -> io::Result<Option<Key>> {
        let admitted = arming.admits(key, self.io.last_read_was_typed());
        if admitted.is_none() && !std::mem::replace(&mut arming.said, true) {
            self.notice(KEYS_THAT_DID_NOT_WAIT_FOR_THE_QUESTION)?;
        }
        Ok(admitted)
    }

    fn keep_what_did_not_wait(&mut self, arming: Arming) {
        if arming.set_aside.is_empty() {
            return;
        }
        let mut kept = arming.set_aside;
        if arming.pasting {
            kept.push_back(Key::PasteEnd);
        }
        kept.extend(std::mem::take(&mut self.typed_ahead));
        self.typed_ahead = kept;
    }

    fn drop_a_line_ending(&mut self) {
        if self.typed_ahead.front() == Some(&Key::Enter) {
            self.typed_ahead.pop_front();
        }
    }

    pub fn ask_permission(
        &mut self,
        prompt: &permission::Prompt,
    ) -> io::Result<Option<crate::cli::run::PromptAnswer>> {
        self.begin_question();
        let answered = self.permission_asked(prompt);
        self.end_question();
        answered
    }

    fn permission_asked(
        &mut self,
        prompt: &permission::Prompt,
    ) -> io::Result<Option<crate::cli::run::PromptAnswer>> {
        if !self.io.reads_a_keyboard() {
            let width = self.width();
            let lines = self.display_context.in_display_context(|| prompt.render(width, self.paint));
            self.write_lines(&lines)?;
            if !self.answers_from_a_pipe {
                self.notice(NOT_ASKED_OF_A_PIPE)?;
                return Ok(None);
            }
            return self.ask_permission_by_line(prompt, width);
        }
        if let permission::Prompt::ConfinementWaiver { .. } = prompt {
            return Ok(Some(match self.ask_type_back(prompt)? {
                true => crate::cli::run::PromptAnswer::Session,
                false => crate::cli::run::PromptAnswer::Deny,
            }));
        }
        let mut held = std::mem::take(&mut self.typed_ahead);
        let early = self.io.typed_before_the_question();
        if !self.io.restores_early_input() { held.extend(self.decoder.feed(&early)); }
        let answered = self.answer_permission(prompt, !held.is_empty() || !early.is_empty());
        self.io.put_back_early_input();
        held.extend(std::mem::take(&mut self.typed_ahead));
        self.typed_ahead = held;
        answered
    }

    fn answer_permission(
        &mut self,
        prompt: &permission::Prompt,
        kept_what_was_typed: bool,
    ) -> io::Result<Option<crate::cli::run::PromptAnswer>> {
        let mut arming = Arming::after(std::time::Duration::ZERO);
        let answered = self.permission_keys(prompt, kept_what_was_typed, &mut arming);
        self.keep_what_did_not_wait(arming);
        answered
    }

    fn permission_keys(
        &mut self,
        prompt: &permission::Prompt,
        kept_what_was_typed: bool,
        arming: &mut Arming,
    ) -> io::Result<Option<crate::cli::run::PromptAnswer>> {
        let width = self.width();
        let lines = self.display_context.in_display_context(|| prompt.render(width, self.paint));
        self.write_lines(&lines)?;
        if kept_what_was_typed {
            self.notice(KEYS_TYPED_BEFORE_THE_QUESTION)?;
        }
        *arming = self.arming();
        let mut bytes = [0u8; 64];
        loop {
            if self.typed_ahead.is_empty() {
                let Some(read) = self.read_an_answer(&mut bytes, self.answers_wanted_by)? else {
                    return Ok(None);
                };
                if read == 0 {
                    return Ok(None);
                }
                self.typed_ahead.extend(self.decoder.feed(&bytes[..read]));
            }
            while let Some(key) = self.typed_ahead.pop_front() {
                let Some(key) = self.admitted(arming, key)? else {
                    continue;
                };
                match key {
                    Key::Char('d') | Key::Char('D') => {
                        self.write_lines(&self.display_context.in_display_context(|| crate::cli::display_redaction::fitted_display_lines(|| prompt.details(), width)))?;
                        self.write_lines(&self.display_context.in_display_context(|| prompt.render(width, self.paint)))?;
                    }
                    Key::Char(ch) => {
                        if let Some(answer) = prompt.answer_key(&ch.to_string()) {
                            self.drop_a_line_ending();
                            return Ok(Some(answer));
                        }
                    }
                    Key::Enter => {
                        if let Some(answer) = prompt.enter_answer() {
                            return Ok(Some(answer));
                        }
                        self.write_lines(&self.display_context.in_display_context(|| prompt.render(width, self.paint)))?;
                    }
                    Key::Interrupt => {
                        crate::cli::interrupt::pressed_at_a_question();
                        return Ok(None);
                    }
                    Key::EndOfFile => return Ok(None),
                    _ => {}
                }
            }
        }
    }

    pub fn ask_yes_or_no(&mut self, question: &str) -> io::Result<Option<bool>> {
        self.begin_question();
        let held = self.set_aside_what_was_typed();
        self.io.asking(true);
        let answered = self.yes_or_no(question);
        let more_keys = held.as_ref().is_some_and(|keys| !keys.is_empty()) || !self.typed_ahead.is_empty() || self.decoder.is_pending();
        let answered = if self.io.authorize_answer(more_keys) { answered } else { Ok(None) };
        self.put_back_what_was_typed(held);
        self.end_question();
        self.io.asking(false);
        answered
    }

    fn yes_or_no(&mut self, question: &str) -> io::Result<Option<bool>> {
        let mut arming = Arming::after(std::time::Duration::ZERO);
        let answered = self.yes_or_no_keys(question, &mut arming);
        self.keep_what_did_not_wait(arming);
        answered
    }

    fn yes_or_no_keys(&mut self, question: &str, arming: &mut Arming) -> io::Result<Option<bool>> {
        if !self.io.reads_a_keyboard() {
            return Ok(self
                .ask_line(question, None, false)?
                .map(|answer| answered_yes(&answer)));
        }
        self.notice(question)?;
        self.say_what_was_set_aside()?;
        *arming = self.arming();
        let mut bytes = [0u8; 64];
        loop {
            if self.typed_ahead.is_empty() {
                let Some(read) = self.read_an_answer(&mut bytes, self.answers_wanted_by)? else {
                    return Ok(None);
                };
                if read == 0 {
                    return Ok(None);
                }
                self.typed_ahead.extend(self.decoder.feed(&bytes[..read]));
            }
            while let Some(key) = self.typed_ahead.pop_front() {
                let Some(key) = self.admitted(arming, key)? else {
                    continue;
                };
                match key {
                    Key::Char('y') | Key::Char('Y') => return Ok(Some(true)),
                    Key::Char('n') | Key::Char('N') => return Ok(Some(false)),
                    Key::Interrupt => {
                        crate::cli::interrupt::pressed_at_a_question();
                        return Ok(None);
                    }
                    Key::Escape | Key::EndOfFile => return Ok(None),
                    _ => {}
                }
            }
        }
    }

    fn ask_permission_by_line(
        &mut self,
        prompt: &permission::Prompt,
        width: usize,
    ) -> io::Result<Option<crate::cli::run::PromptAnswer>> {
        let mut arming = self.arming();
        let answered = self.permission_lines(prompt, width, &mut arming);
        self.keep_what_did_not_wait(arming);
        answered
    }

    fn permission_lines(
        &mut self,
        prompt: &permission::Prompt,
        width: usize,
        arming: &mut Arming,
    ) -> io::Result<Option<crate::cli::run::PromptAnswer>> {
        let mut typed = String::new();
        let mut bytes = [0u8; 64];
        loop {
            if self.typed_ahead.is_empty() {
                let Some(read) = self.read_an_answer(&mut bytes, self.answers_wanted_by)? else {
                    return Ok(None);
                };
                if read == 0 {
                    let last = typed.trim();
                    return Ok(match last.is_empty() {
                        true => None,
                        false => prompt.answer_key(last),
                    });
                }
                self.typed_ahead.extend(self.decoder.feed(&bytes[..read]));
            }
            while let Some(key) = self.typed_ahead.pop_front() {
                let Some(key) = self.admitted(arming, key)? else {
                    continue;
                };
                match key {
                    Key::Char(ch) => typed.push(ch),
                    Key::Enter => {
                        let line = std::mem::take(&mut typed);
                        let line = line.trim();
                        if line.eq_ignore_ascii_case("d") || line.eq_ignore_ascii_case("details") {
                            self.write_lines(&self.display_context.in_display_context(|| crate::cli::display_redaction::fitted_display_lines(|| prompt.details(), width)))?;
                        } else {
                            let answer = match line.is_empty() {
                                true => prompt.enter_answer(),
                                false => prompt.answer_key(line),
                            };
                            if let Some(answer) = answer {
                                return Ok(Some(answer));
                            }
                        }
                        self.write_lines(&self.display_context.in_display_context(|| prompt.render(width, self.paint)))?;
                    }
                    Key::Interrupt => {
                        crate::cli::interrupt::pressed_at_a_question();
                        return Ok(None);
                    }
                    Key::EndOfFile => return Ok(None),
                    _ => {}
                }
            }
        }
    }

    pub fn ask_choice(&mut self, title: &str, options: &[String]) -> io::Result<Option<usize>> {
        self.begin_question();
        let held = self.set_aside_what_was_typed();
        self.io.asking(true);
        let answered = self.choose_from(title, options);
        let more_keys = held.as_ref().is_some_and(|keys| !keys.is_empty()) || !self.typed_ahead.is_empty() || self.decoder.is_pending();
        let answered = if self.io.authorize_answer(more_keys) { answered } else { Ok(None) };
        self.put_back_what_was_typed(held);
        self.end_question();
        self.io.asking(false);
        answered
    }

    fn choose_from(&mut self, title: &str, options: &[String]) -> io::Result<Option<usize>> {
        let mut arming = Arming::after(std::time::Duration::ZERO);
        let answered = self.choice_keys(title, options, &mut arming);
        self.keep_what_did_not_wait(arming);
        answered
    }

    fn choice_keys(&mut self, title: &str, options: &[String], arming: &mut Arming) -> io::Result<Option<usize>> {
        let title = &super::sanitize::strip_control(title);
        let options = &options.iter().map(|option| super::sanitize::strip_control(option)).collect::<Vec<_>>();
        let mut lines = vec![
            self.paint.wrap(super::palette::PATRIOT_RED, title),
            String::new(),
        ];
        for (index, option) in options.iter().enumerate() {
            lines.push(format!("  {}. {option}", index + 1));
        }
        lines.push(String::new());
        lines.push(self.paint.wrap(
            super::palette::DIM_LINEN,
            "  Number then Enter. Enter alone cancels.",
        ));
        self.io.said_with_kind(
            &std::iter::once(title.to_string())
                .chain(options.iter().enumerate().map(|(index, option)| format!("{}. {option}", index + 1)))
                .collect::<Vec<_>>()
                .join("\n"),
            self.said_kind,
        );
        self.write_lines(&lines)?;
        self.say_what_was_set_aside()?;
        *arming = self.arming();

        let mut typed = String::new();
        let mut bytes = [0u8; 64];
        loop {
            if self.typed_ahead.is_empty() {
                let Some(read) = self.read_an_answer(&mut bytes, self.answers_wanted_by)? else {
                    return Ok(None);
                };
                if read == 0 {
                    self.input_closed = true;
                    return Ok(None);
                }
                self.typed_ahead.extend(self.decoder.feed(&bytes[..read]));
            }
            while let Some(key) = self.typed_ahead.pop_front() {
                let Some(key) = self.admitted(arming, key)? else {
                    continue;
                };
                match key {
                    Key::Char(ch) => typed.push(ch),
                    Key::Backspace => {
                        typed.pop();
                    }
                    Key::Enter => {
                        if typed.is_empty() {
                            return Ok(None);
                        }
                        match typed.trim().parse::<usize>() {
                            Ok(n) if n >= 1 && n <= options.len() => return Ok(Some(n - 1)),
                            _ => {
                                typed.clear();
                                self.notice("Not one of the numbers listed. Try again.")?;
                            }
                        }
                    }
                    Key::Interrupt => {
                        crate::cli::interrupt::pressed_at_a_question();
                        return Ok(None);
                    }
                    Key::EndOfFile | Key::Escape => return Ok(None),
                    _ => {}
                }
            }
        }
    }

    pub fn ask_line_within(
        &mut self,
        prompt: &str,
        within: std::time::Duration,
    ) -> io::Result<Bounded> {
        self.prompt_line(
            prompt,
            None,
            false,
            Some(std::time::Instant::now() + within),
        )
    }

    pub fn speaking_for<R>(&mut self, kind: Option<&'static str>, asked: impl FnOnce(&mut Self) -> R) -> R {
        let held = std::mem::replace(&mut self.said_kind, kind);
        let out = asked(self);
        self.said_kind = held;
        out
    }

    pub fn ask_line_kind(&mut self, prompt: &str, kind: &'static str) -> io::Result<Option<String>> {
        self.said_kind = Some(kind);
        let result = self.ask_line(prompt, None, false);
        self.said_kind = None;
        result
    }

    pub fn ask_line(
        &mut self,
        prompt: &str,
        default: Option<&str>,
        mask: bool,
    ) -> io::Result<Option<String>> {
        Ok(match self.prompt_line(prompt, default, mask, None)? {
            Bounded::Line(line) => Some(line),
            _ => None,
        })
    }

    fn prompt_line(
        &mut self,
        prompt: &str,
        default: Option<&str>,
        mask: bool,
        deadline: Option<std::time::Instant>,
    ) -> io::Result<Bounded> {
        self.begin_question();
        let held = self.set_aside_what_was_typed();
        self.io.asking_for_a_secret(mask);
        self.io.asking(true);
        let answered = self.prompt_line_waiting(prompt, default, mask, deadline);
        let more_keys = held.as_ref().is_some_and(|keys| !keys.is_empty()) || !self.typed_ahead.is_empty() || self.decoder.is_pending();
        let answered = if self.io.authorize_answer(more_keys) { answered } else { Ok(Bounded::Canceled) };
        self.put_back_what_was_typed(held);
        self.end_question();
        self.io.asking(false);
        self.io.asking_for_a_secret(false);
        answered
    }

    fn prompt_line_waiting(
        &mut self,
        prompt: &str,
        default: Option<&str>,
        mask: bool,
        deadline: Option<std::time::Instant>,
    ) -> io::Result<Bounded> {
        let prompt = &super::sanitize::strip_control(prompt);
        let default = default.map(super::sanitize::strip_control);
        let default = default.as_deref();
        let shown = match default {
            Some(value) if !value.is_empty() => format!("{prompt} [{value}]: "),
            _ => format!("{prompt}: "),
        };
        match mask {
            true => self.io.said_with_kind(&format!("{prompt}:"), self.said_kind),
            false => self.io.said_with_kind(shown.trim_end(), self.said_kind),
        }
        self.say_what_was_set_aside()?;
        self.write_lines(&[self.paint.wrap(super::palette::LINEN, &shown)])?;

        let mut typed = Buffer::new();
        let mut bytes = [0u8; 512];
        let by = match (deadline, self.answers_wanted_by) {
            (Some(asked), Some(wanted)) => Some(asked.min(wanted)),
            (asked, wanted) => asked.or(wanted),
        };
        loop {
            if self.typed_ahead.is_empty() {
                let Some(read) = self.read_an_answer(&mut bytes, by)? else {
                    return Ok(Bounded::TimedOut);
                };
                if read == 0 {
                    self.input_closed = true;
                    return Ok(Bounded::Closed);
                }
                self.typed_ahead.extend(self.decoder.feed(&bytes[..read]));
            }
            while let Some(key) = self.typed_ahead.pop_front() {
                match key {
                    Key::Enter => {
                        if self.tty_now().is_interactive() {
                            self.write_transient("\r\n")?;
                        }
                        let text = typed.text();
                        let text = text.trim();
                        if text.is_empty() {
                            return Ok(match default.filter(|d| !d.is_empty()) {
                                Some(value) => Bounded::Line(value.to_string()),
                                None => Bounded::Canceled,
                            });
                        }
                        return Ok(Bounded::Line(text.to_string()));
                    }
                    Key::Interrupt => {
                        crate::cli::interrupt::pressed_at_a_question();
                        return Ok(Bounded::Canceled);
                    }
                    Key::EndOfFile | Key::Escape => {
                        return Ok(Bounded::Canceled);
                    }
                    other => {
                        let before = typed.len();
                        typed.key(&other);
                        if self.tty_now().is_interactive() && typed.len() != before {
                            let grew = typed.len() > before;
                            let echo = if !grew {
                                "\u{8} \u{8}".to_string()
                            } else if mask {
                                "*".to_string()
                            } else {
                                typed.text().chars().last().unwrap_or(' ').to_string()
                            };
                            self.write_transient(&echo)?;
                        }
                    }
                }
            }
        }
    }

    #[allow(clippy::doc_overindented_list_items)]
    pub fn ask_type_back(&mut self, prompt: &permission::Prompt) -> io::Result<bool> {
        self.begin_question();
        let held = self.set_aside_what_was_typed();
        self.io.asking(true);
        let answered = self.typed_back(prompt);
        let more_keys = held.as_ref().is_some_and(|keys| !keys.is_empty()) || !self.typed_ahead.is_empty() || self.decoder.is_pending();
        let answered = if self.io.authorize_answer(more_keys) { answered } else { Ok(false) };
        self.put_back_what_was_typed(held);
        self.end_question();
        self.io.asking(false);
        answered
    }

    fn typed_back(&mut self, prompt: &permission::Prompt) -> io::Result<bool> {
        let mut arming = Arming::after(std::time::Duration::ZERO);
        let answered = self.typed_back_keys(prompt, &mut arming);
        self.keep_what_did_not_wait(arming);
        answered
    }

    fn typed_back_keys(&mut self, prompt: &permission::Prompt, arming: &mut Arming) -> io::Result<bool> {
        self.io.said_to_the_operator(&prompt.facts().join("\n"));
        let width = self.width();
        let lines = self.display_context.in_display_context(|| prompt.render(width, self.paint));
        self.write_lines(&lines)?;
        self.say_what_was_set_aside()?;
        if !prompt.asks_to_type_back() {
            return Ok(false);
        }
        if !self.io.reads_a_keyboard() && !self.answers_from_a_pipe {
            self.notice(NOT_ASKED_OF_A_PIPE)?;
            return Ok(false);
        }
        *arming = self.arming();
        let mut typed = Buffer::new();
        let mut bytes = [0u8; 256];
        loop {
            if self.typed_ahead.is_empty() {
                let read = self.io.read(&mut bytes)?;
                if read == 0 {
                    return Ok(false);
                }
                self.typed_ahead.extend(self.decoder.feed(&bytes[..read]));
            }
            while let Some(key) = self.typed_ahead.pop_front() {
                let Some(key) = self.admitted(arming, key)? else {
                    continue;
                };
                match key {
                    Key::Enter => {
                        return Ok(prompt.accepts_typed(&typed.text()));
                    }
                    Key::Char('d') | Key::Char('D') if typed.text().is_empty() => {
                        self.write_lines(&self.display_context.in_display_context(|| crate::cli::display_redaction::fitted_display_lines(|| prompt.details(), width)))?;
                        self.write_lines(&lines)?;
                    }
                    Key::Interrupt => {
                        crate::cli::interrupt::pressed_at_a_question();
                        return Ok(false);
                    }
                    Key::EndOfFile => return Ok(false),
                    other => {
                        typed.key(&other);
                    }
                }
            }
        }
    }

    pub fn turn_ended(&mut self, finished: bool) -> io::Result<()> {
        let width = self.width();
        let lines = header::turn_separator(width, self.paint, finished);
        self.write_lines(&lines)
    }

    pub fn tell_a_watching_page(&mut self, said: &str) {
        self.io.said_to_the_operator(said);
    }

    pub fn goodbye(&mut self, said: &str) -> io::Result<()> {
        if self.tty_now().is_interactive() {
            self.write_transient(term::ansi::BRACKETED_PASTE_OFF)?;
        }
        self.paste_on = false;
        let line = self.paint.wrap(LINEN, &layout::left_align(said, layout::INDENT));
        self.write(&format!("{line}\n"))
    }
}

impl<T: Io> crate::cli::settings::Ask for Screen<T> {
    fn answer_needs(&mut self, level: crate::daemon::levels::Level) { self.require_answers_at(level); }
    fn choice(&mut self, title: &str, options: &[String]) -> io::Result<Option<usize>> {
        self.ask_choice(title, options)
    }

    fn line(
        &mut self,
        prompt: &str,
        default: Option<&str>,
        mask: bool,
    ) -> io::Result<Option<String>> {
        self.ask_line(prompt, default, mask)
    }

    fn say(&mut self, text: &str) -> io::Result<()> {
        self.notice(text)
    }

    fn an_editor_reaches_the_operator(&self) -> bool {
        self.io.an_editor_reaches_the_operator()
    }

    fn confirm_with_one_key(&mut self, question: &str) -> io::Result<Option<bool>> {
        self.ask_yes_or_no(question)
    }
}

pub fn answered_yes(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

#[cfg(test)]
mod one_key_tests {
    #[test]
    fn a_yes_or_no_is_one_keystroke_and_escape_answers_nothing() {
        let answer = |keys: &str| {
            super::tests_support::scripted(keys)
                .ask_yes_or_no("DELETE \"x\"? Y/N")
                .unwrap()
        };
        assert_eq!(answer("y"), Some(true));
        assert_eq!(answer("N"), Some(false));
        assert_eq!(answer("qy"), Some(true), "a key that is not an answer is passed over");
        assert_eq!(answer("\x1b"), None);
        assert_eq!(answer(""), None);
    }

    struct Piped {
        input: Vec<u8>,
        at: usize,
    }

    impl super::Io for Piped {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.at >= self.input.len() {
                return Ok(0);
            }
            buf[0] = self.input[self.at];
            self.at += 1;
            Ok(1)
        }
        fn write(&mut self, _: &[u8]) -> std::io::Result<()> {
            Ok(())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
        fn size(&self) -> super::Size {
            super::Size { width: 80, height: 24 }
        }
        fn reads_a_keyboard(&self) -> bool {
            false
        }
        fn poll(&mut self, _: u64) -> bool {
            self.at < self.input.len()
        }
    }

    #[test]
    fn a_yes_typed_as_a_word_on_a_pipe_is_read_as_yes() {
        let answer = |line: &str| {
            let mut screen = super::Screen::at(
                Piped { input: line.as_bytes().to_vec(), at: 0 },
                super::Menu::new(vec![], vec![], vec![]),
                super::Readouts::default(),
                super::Paint::Off, crate::storage::scratch::root(),
            );
            screen.ask_yes_or_no("DELETE \"x\"? Y/N").unwrap()
        };
        assert_eq!(answer("yes\n"), Some(true), "a piped `yes` was read as no");
        assert_eq!(answer("no\n"), Some(false));
    }

    #[test]
    fn every_option_on_a_numbered_list_carries_its_number() {
        let mut screen = super::tests_support::scripted("\r");
        let options = vec!["Fetch it".to_string(), "Leave it".to_string()];
        let _ = screen.ask_choice("Fetch its prompt?", &options).unwrap();
        let mut through_settings = super::tests_support::scripted("\r");
        let _ = crate::cli::settings::Ask::choice(&mut through_settings, "Prompt library", &options).unwrap();
        for (surface, shown) in [
            ("a numbered list", String::from_utf8_lossy(&screen.io().out).to_string()),
            ("a settings menu", String::from_utf8_lossy(&through_settings.io().out).to_string()),
        ] {
            assert!(
                shown.contains("1. Fetch it") && shown.contains("2. Leave it"),
                "{surface} asks for a number and shows options without one:\n{shown}"
            );
            assert!(!shown.contains("1. 1."), "{surface} numbers an option twice:\n{shown}");
        }
    }

    #[test]
    fn a_typed_yes_is_read_as_yes_and_anything_else_as_no() {
        for said in ["y", "Y", "yes", " Yes ", "YES"] {
            assert!(super::answered_yes(said), "`{said}` was read as no");
        }
        for said in ["", "n", "no", "yep", "sure"] {
            assert!(!super::answered_yes(said), "`{said}` was read as yes");
        }
    }
}

#[cfg(test)]
pub mod tests_support {
    use super::*;

    pub struct Silent {
        pub keyboard: bool,
    }

    impl Io for Silent {
        fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
            panic!("a question read input the terminal never offered, so it waited past the turn's time");
        }
        fn write(&mut self, _bytes: &[u8]) -> io::Result<()> {
            Ok(())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn size(&self) -> Size {
            Size { width: 80, height: 24 }
        }
        fn reads_a_keyboard(&self) -> bool {
            self.keyboard
        }
        fn poll(&mut self, timeout_ms: u64) -> bool {
            std::thread::sleep(std::time::Duration::from_millis(timeout_ms));
            false
        }
    }

    pub fn over<T: Io>(io: T) -> Screen<T> {
        let readouts = Readouts {
            context_used: 0,
            context_estimated: false,
            context_total: 0,
            adapter: "openai_compat".into(),
            provider: String::new(),
            self_hosted: false,
            reported_cost: None,
            cost_before_this_run: None,
            cost_missed: false,
            token_rate: None,
        };
        Screen::at(io, Menu::new(vec![], vec![], vec![]), readouts, Paint::Off, crate::storage::scratch::root())
    }

    pub struct ClosedAtOnce;

    impl Io for ClosedAtOnce {
        fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
            Ok(0)
        }
        fn write(&mut self, _bytes: &[u8]) -> io::Result<()> {
            Ok(())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn size(&self) -> Size {
            Size { width: 80, height: 24 }
        }
        fn poll(&mut self, _timeout_ms: u64) -> bool {
            false
        }
    }


    pub struct Keys {
        input: Vec<u8>,
        at: usize,
        pub out: Vec<u8>,
        revocations: Vec<(String, String)>,
    }

    impl Keys {
        pub fn of(keys: &[u8]) -> Keys {
            Keys { input: keys.to_vec(), at: 0, out: Vec::new(), revocations: Vec::new() }
        }
    }

    pub fn readouts() -> Readouts {
        Readouts {
            context_used: 0,
            context_estimated: false,
            context_total: 128_000,
            adapter: "openai_compat".into(),
            provider: String::new(),
            self_hosted: false,
            reported_cost: None,
            cost_before_this_run: None,
            cost_missed: false,
            token_rate: None,
        }
    }

    impl Keys {
        pub fn queue_revocation(&mut self, grant_id: &str, operator: &str) {
            self.revocations
                .push((grant_id.to_string(), operator.to_string()));
        }
    }

    impl Io for Keys {
        fn take_revocations(&mut self) -> Vec<Revocation> {
            std::mem::take(&mut self.revocations).into_iter().map(|(grant_id, operator)| Revocation { what: Revoked::Grant(grant_id), operator, completed: None }).collect()
        }

        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.at >= self.input.len() {
                return Ok(0);
            }
            buf[0] = self.input[self.at];
            self.at += 1;
            Ok(1)
        }
        fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.out.extend_from_slice(bytes);
            Ok(())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn size(&self) -> Size {
            Size {
                width: 80,
                height: 24,
            }
        }
        fn poll(&mut self, _timeout_ms: u64) -> bool {
            self.at < self.input.len()
        }
    }

    pub fn scripted(keys: &str) -> Screen<Keys> {
        let io = Keys {
            input: keys.as_bytes().to_vec(),
            at: 0,
            out: Vec::new(),
            revocations: Vec::new(),
        };
        let menu = Menu::new(vec![], vec![], vec![]);
        let readouts = Readouts {
            context_used: 0,
            context_estimated: false,
            context_total: 128_000,
            adapter: "openai_compat".into(),
            provider: String::new(),
            self_hosted: false,
            reported_cost: None,
            cost_before_this_run: None,
            cost_missed: false,
            token_rate: None,
        };
        let mut screen = Screen::at(io, menu, readouts, Paint::Off, crate::storage::scratch::root());
        screen.tty = Tty::Interactive;
        screen
    }
}

fn timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let day = secs % 86_400;
    format!("{:02}{:02}{:02}", day / 3600, (day % 3600) / 60, day % 60)
}

#[cfg(test)]
mod tests {
    use super::super::palette::strip_ansi;
    use super::super::statusbar::ModeEntry;
    use super::*;

    #[test]
    fn an_attended_terminal_question_preserves_the_idle_budget_while_waiting() {
        struct Answering { clock: crate::session::idle::TestClock }
        impl Io for Answering {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                self.clock.advance(std::time::Duration::from_secs(60));
                bytes[..2].copy_from_slice(b"n\n"); Ok(2)
            }
            fn write(&mut self, _: &[u8]) -> io::Result<()> { Ok(()) }
            fn flush(&mut self) -> io::Result<()> { Ok(()) }
            fn size(&self) -> Size { Size { width: 80, height: 24 } }
            fn tty(&self) -> Tty { Tty::Piped }
            fn poll(&mut self, within: u64) -> bool { within != 0 }
        }
        let clock = crate::session::idle::TestClock::default();
        crate::session::idle::with_clock(std::time::Duration::from_millis(700), clock.clone(), || {
            let watch = crate::session::idle::Watch::start(None).unwrap();
            let mut screen = Screen::at(Answering { clock }, Menu::new(vec![], vec![], vec![]), Readouts::default(), Paint::Off, crate::storage::scratch::root());
            assert_eq!(screen.ask_yes_or_no("Continue?").unwrap(), Some(false));
            assert!(!watch.finish(), "the operator's thinking time exhausted the idle turn budget");
        });
    }

    struct Script {
        bursts: Vec<Vec<u8>>,
        burst: usize,
        at: usize,
        pub out: Vec<u8>,
        size: Size,
        keyboard: bool,
        device_line_pending: bool,
    }

    impl Script {
        fn new(input: &[u8]) -> Script {
            Script::bursts(&[input])
        }

        fn bursts(bursts: &[&[u8]]) -> Script {
            Script {
                bursts: bursts.iter().map(|b| b.to_vec()).collect(),
                burst: 0,
                at: 0,
                out: Vec::new(),
                size: Size {
                    width: 80,
                    height: 24,
                },
                keyboard: true,
                device_line_pending: false,
            }
        }

        fn advance(&mut self) {
            while self.burst < self.bursts.len() && self.at >= self.bursts[self.burst].len() {
                self.burst += 1;
                self.at = 0;
            }
        }
    }

    impl Io for Script {
        fn authorize_typed_line(&mut self, text: &str, _menu: &Menu, _modes: &[crate::modes::package::ModePackage], more_keys: bool) -> Result<(), String> {
            if self.device_line_pending && text == "/mode loose" { return Err("this command needs admin".into()); }
            if !more_keys { self.device_line_pending = false; }
            Ok(())
        }

        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.advance();
            if self.burst >= self.bursts.len() {
                return Ok(0);
            }
            buf[0] = self.bursts[self.burst][self.at];
            self.at += 1;
            Ok(1)
        }

        fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.out.extend_from_slice(bytes);
            Ok(())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }

        fn size(&self) -> Size {
            self.size
        }

        fn poll(&mut self, _timeout_ms: u64) -> bool {
            self.burst < self.bursts.len() && self.at < self.bursts[self.burst].len()
        }

        fn reads_a_keyboard(&self) -> bool {
            self.keyboard
        }
    }

    #[test]
    fn text_put_into_the_field_joins_what_is_already_there() {
        let mut s = screen(b"");
        s.insert_at_cursor("first ").unwrap();
        s.insert_at_cursor("second").unwrap();
        assert_eq!(
            s.typed(),
            "first second",
            "a second insert replaced the field rather than joining it"
        );
    }

    #[test]
    fn what_is_typed_after_text_is_put_into_the_field_lands_at_the_end_of_it() {
        let mut s = screen(b"!\r");
        s.insert_at_cursor("kept").unwrap();
        let Turn::Prompt { expanded, .. } = s.read_turn().unwrap() else {
            panic!("the field did not become a turn");
        };
        assert_eq!(
            expanded, "kept!",
            "the field was emptied before the operator could send what was put \
             in it, or the cursor was not left where they would carry on typing"
        );
    }

    #[test]
    fn a_menu_command_retains_the_principal_of_a_pending_input_line() {
        let mut screen = screen(&[]);
        screen.io.device_line_pending = true;
        screen.buffer.insert_str("/mode loose");
        screen.menu.focused = true;
        assert!(screen.apply_menu(MenuKey::Enter).unwrap().is_some());
        assert!(matches!(screen.finish_turn().unwrap(), Turn::Control), "a menu action discarded the pending line's device authority and let its privileged command execute");
    }

    fn screen(input: &[u8]) -> Screen<Script> {
        screen_of(Script::new(input))
    }

    fn screen_bursts(bursts: &[&[u8]]) -> Screen<Script> {
        screen_of(Script::bursts(bursts))
    }

    fn screen_of(script: Script) -> Screen<Script> {
        let menu = Menu::new(
            vec![
                ModeEntry::new("Deep Reasoning", &[]),
                ModeEntry::new("Stealth", &["Rebel"]),
                ModeEntry::new("Rebel", &["Stealth"]),
            ],
            vec!["GPT-OSS-120B".into(), "Claude Sonnet 4".into()],
            vec![
                super::statusbar::AgentEntry::new("Minuteman"),
                super::statusbar::AgentEntry::new("Pathfinder"),
            ],
        );
        let readouts = Readouts {
            context_used: 14_200,
            context_estimated: false,
            context_total: 128_000,
            adapter: "openai_compat".into(),
            provider: String::new(),
            self_hosted: false,
            reported_cost: Some(0.0427),
            cost_before_this_run: None,
            cost_missed: false,
            token_rate: None,
        };
        let mut screen = Screen::at(script, menu, readouts, Paint::Off, crate::storage::scratch::root());
        screen.tty = Tty::Interactive;
        screen
    }

    fn output(screen: &Screen<Script>) -> String {
        strip_ansi(&String::from_utf8_lossy(&screen.io.out))
    }

    #[test]
    fn outside_text_shown_as_a_notice_or_an_error_is_redacted_like_the_agents() {
        let root = crate::storage::scratch::root().join(format!(
            "screen-notice-redacted-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let home = root.join("home");
        let project = root.join("project");
        std::fs::create_dir_all(home.join(".resolute")).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        let secret = "configured-but-echoed-58812044";
        std::fs::write(home.join(".resolute/config.toml"), format!("[secrets]\nserver_token = \"{secret}\"\n")).unwrap();
        let layout = crate::storage::Layout::at(home.join(".resolute"));
        let mut screen = screen(b"");
        screen.reread_display_secrets(&project, &layout);
        screen.notice(&format!("MCP server `x` is asking you a question: is {secret} right?")).unwrap();
        screen.error(&format!("the server said: {secret} was refused")).unwrap();
        let shown = output(&screen);
        let _ = std::fs::remove_dir_all(&root);
        assert!(!shown.contains(secret), "a configured secret in outside text reached the screen:\n{shown}");
        assert!(shown.contains("asking you a question"), "the control failed: the notice itself was not shown:\n{shown}");
    }

    #[test]
    fn a_screen_rereads_a_secret_stored_after_its_first_draw() {
        let root = crate::storage::scratch::root().join(format!(
            "screen-display-reread-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let home = root.join("home");
        let project = root.join("project");
        std::fs::create_dir_all(home.join(".resolute")).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        let mut screen = screen(b"");
        let layout = crate::storage::Layout::at(home.join(".resolute"));
        screen.display_context.reread(&project, &layout);
        let secret = "stored-after-screen-started-77140022";
        std::fs::write(
            home.join(".resolute/config.toml"),
            format!("[secrets]\nlate_token = \"{secret}\"\n"),
        )
        .unwrap();

        screen.reread_display_secrets(&project, &layout);
        let drawn = screen.display_context.in_display_context(|| {
            crate::cli::display_redaction::redact_display_text(secret)
        });

        assert!(
            !drawn.contains(secret),
            "the next screen draw exposed the stored secret"
        );
        assert!(
            drawn.contains("REDACTED"),
            "the next screen draw merely dropped the value"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn typing_and_pressing_enter_produces_a_prompt() {
        let mut s = screen(b"hello there\r");
        let turn = s.read_turn().unwrap();
        assert_eq!(
            turn,
            Turn::Prompt {
                displayed: "hello there".into(),
                expanded: "hello there".into()
            }
        );
    }

    #[test]
    fn the_operators_text_is_echoed_right_aligned_into_the_chat_log() {
        let mut s = screen(b"hi\r");
        s.read_turn().unwrap();
        let out = output(&s);
        let echoed = out.lines().find(|l| l.trim() == "hi").unwrap();
        assert!(echoed.starts_with(' '), "{echoed:?}");
    }

    #[test]
    fn ctrl_c_disconnects_the_client_and_does_not_end_the_session() {
        let mut s = screen(b"\x03");
        assert_eq!(s.read_turn().unwrap(), Turn::Disconnected);
    }

    #[test]
    fn ctrl_d_disconnects_the_client_too() {
        let mut s = screen(b"\x04");
        assert_eq!(s.read_turn().unwrap(), Turn::Disconnected);
    }

    #[test]
    fn the_end_command_ends_the_session_for_real() {
        let mut s = screen(b"/end\r");
        assert_eq!(s.read_turn().unwrap(), Turn::Ended);
    }

    #[test]
    fn a_slash_command_is_reported_separately_from_a_prompt() {
        let mut s = screen(b"/mode\r");
        assert_eq!(s.read_turn().unwrap(), Turn::Slash("/mode".into()));
    }

    #[test]
    fn closed_input_with_a_buffered_line_still_submits_it() {
        let mut s = screen(b"piped prompt");
        assert_eq!(
            s.read_turn().unwrap(),
            Turn::Prompt {
                displayed: "piped prompt".into(),
                expanded: "piped prompt".into()
            }
        );
    }

    #[test]
    fn closed_input_with_nothing_buffered_disconnects_cleanly() {
        let mut s = screen(b"");
        assert_eq!(s.read_turn().unwrap(), Turn::Disconnected);
    }

    #[test]
    fn backspace_edits_the_line_before_it_is_sent() {
        let mut s = screen(b"helxo\x7f\x7flo\r");
        let Turn::Prompt { displayed, .. } = s.read_turn().unwrap() else {
            panic!("expected a prompt");
        };
        assert_eq!(displayed, "hello");
    }

    #[test]
    fn alt_m_opens_the_menu_and_enter_asks_for_the_mode_the_way_slash_mode_does() {
        let mut s = screen_bursts(&[b"\x1bm", b"\r"]);
        assert_eq!(
            s.read_turn().unwrap(),
            Turn::Slash("/mode Deep Reasoning".into()),
            "the drawer changed the mode list itself, past the rebuild, the overlap ruling and the log `/mode` gives"
        );
        assert!(!s.menu.is_active("Deep Reasoning"), "the drawer turned the mode on before `/mode` ruled on it");
        assert!(s.menu.focused, "the panel must stay open for multi-select");
    }

    #[test]
    fn a_printable_key_is_ignored_while_the_menu_has_focus() {
        let mut s = screen_bursts(&[b"\x1bm", b"x", b"\x1bm", b"hi\r"]);
        let turn = s.read_turn().unwrap();
        assert_eq!(
            turn,
            Turn::Prompt {
                displayed: "hi".into(),
                expanded: "hi".into()
            },
            "the x leaked into the input buffer"
        );
    }

    #[test]
    fn escape_closes_the_menu_and_typing_resumes() {
        let mut s = screen_bursts(&[b"\x1bm", b"\x1b", b"hi\r"]);
        let turn = s.read_turn().unwrap();
        assert!(!s.menu.focused);
        assert_eq!(
            turn,
            Turn::Prompt {
                displayed: "hi".into(),
                expanded: "hi".into()
            }
        );
    }

    #[test]
    fn an_arrow_key_is_not_mistaken_for_escape_when_its_bytes_arrive_together() {
        let mut s = screen_bursts(&[b"\x1bm", b"\x1b[B", b"\r"]);
        assert_eq!(s.read_turn().unwrap(), Turn::Slash("/mode Stealth".into()), "Down did not move the cursor");
        assert!(
            s.menu.focused,
            "the menu closed as if Escape had been pressed"
        );
    }

    #[test]
    fn arrow_keys_navigate_the_menu_only_while_it_has_focus() {
        let mut s = screen(b"ac\x1b[Db\r");
        let Turn::Prompt { displayed, .. } = s.read_turn().unwrap() else {
            panic!("expected a prompt");
        };
        assert_eq!(displayed, "abc");
        assert!(!s.menu.focused);
    }

    #[test]
    fn selecting_a_model_closes_the_menu_and_changes_the_status_bar() {
        let mut s = screen(b"\x1bm\x1b[C\x1b[B\r");
        s.read_turn().unwrap();
        assert_eq!(s.menu.model, 1);
        assert!(!s.menu.focused);
        assert!(output(&s).contains("Claude Sonnet 4"));
    }

    #[test]
    fn a_conflicting_mode_is_refused_and_the_panel_stays_open() {
        let mut s = screen(b"\x1bm\x1b[B\r\x1b[B\r");
        assert_eq!(s.read_turn().unwrap(), Turn::Slash("/mode Stealth".into()));
        s.menu.active_modes.push("Stealth".into());
        assert_ne!(s.read_turn().unwrap(), Turn::Slash("/mode Rebel".into()), "the conflict was not refused");
        assert!(!s.menu.is_active("Rebel"), "the conflict was not refused");
        assert!(s.menu.focused, "the panel closed on a refusal");
    }

    #[test]
    fn a_small_bracketed_paste_is_inserted_inline() {
        let mut s = screen(b"\x1b[200~two\nlines\x1b[201~\r");
        let Turn::Prompt { displayed, .. } = s.read_turn().unwrap() else {
            panic!("expected a prompt");
        };
        assert_eq!(displayed, "two\nlines");
    }

    #[test]
    fn an_enter_inside_a_paste_does_not_submit_the_turn() {
        let mut s = screen(b"\x1b[200~a\rb\x1b[201~ end\r");
        let Turn::Prompt { displayed, .. } = s.read_turn().unwrap() else {
            panic!("the paste's Enter submitted the turn");
        };
        assert_eq!(displayed, "a\nb end");
    }

    #[test]
    fn a_paste_keeps_its_tabs() {
        let mut s = screen(b"\x1b[200~build:\n\tcargo build\x1b[201~\r");
        let Turn::Prompt { displayed, .. } = s.read_turn().unwrap() else {
            panic!("expected a prompt");
        };
        assert_eq!(displayed, "build:\n\tcargo build", "a tab in a paste was dropped");
    }

    #[test]
    fn a_paste_with_windows_line_endings_has_one_newline_per_line() {
        let mut s = screen(b"\x1b[200~one\r\ntwo\x1b[201~\r");
        let Turn::Prompt { displayed, .. } = s.read_turn().unwrap() else {
            panic!("expected a prompt");
        };
        assert_eq!(displayed, "one\ntwo", "a CRLF in a paste became two line breaks");
    }

    #[test]
    fn ctrl_c_ends_a_paste_whose_end_never_came() {
        let mut s = screen(b"\x1b[200~half\x03next\r");
        assert!(
            matches!(s.read_turn().unwrap(), Turn::Disconnected),
            "Ctrl-C inside a paste that never ended was swallowed"
        );
        let Turn::Prompt { displayed, .. } = s.read_turn().unwrap() else {
            panic!("the input stayed stuck in the unfinished paste after Ctrl-C");
        };
        assert_eq!(displayed, "halfnext");
    }

    #[test]
    fn a_large_paste_collapses_to_a_placeholder_and_expands_for_the_agent() {
        let dir =
            crate::storage::scratch::root().join(format!("resolute-screen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let body: String = (0..10).map(|i| format!("line {i}\n")).collect();
        let mut input = b"\x1b[200~".to_vec();
        input.extend_from_slice(body.as_bytes());
        input.extend_from_slice(b"\x1b[201~\r");

        let mut s = screen(&input);
        s.data_root = dir.clone();
        let Turn::Prompt {
            displayed,
            expanded,
        } = s.read_turn().unwrap()
        else {
            panic!("expected a prompt");
        };
        assert!(displayed.starts_with("[Pasted text #1:"), "{displayed}");
        assert_eq!(expanded, body);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_long_paste_onto_a_slash_command_is_not_collapsed() {
        let mut input = b"/prompt \x1b[200~".to_vec();
        input.extend_from_slice("x\n".repeat(20).as_bytes());
        input.extend_from_slice(b"\x1b[201~\r");
        let mut s = screen(&input);
        s.data_root = crate::storage::scratch::root();
        let turn = s.read_turn().unwrap();
        assert!(matches!(turn, Turn::Slash(_)), "{turn:?}");
        let Turn::Slash(command) = turn else {
            unreachable!()
        };
        assert!(!command.contains("Pasted text"));
    }

    #[test]
    fn the_header_clears_the_screen_and_enables_bracketed_paste() {
        let mut s = screen(b"");
        s.draw_header("0.1.0").unwrap();
        let raw = String::from_utf8_lossy(&s.io.out).to_string();
        assert!(raw.contains("\x1b[2J"));
        assert!(raw.contains(term::ansi::BRACKETED_PASTE_ON));
        assert!(output(&s).contains("BORN IN THE U.S.A"));
    }

    #[test]
    fn goodbye_turns_bracketed_paste_back_off() {
        let mut s = screen(b"");
        s.goodbye(input::SESSION_ENDED).unwrap();
        let raw = String::from_utf8_lossy(&s.io.out).to_string();
        assert!(raw.contains(term::ansi::BRACKETED_PASTE_OFF));
        assert!(output(&s).contains("Session ended."));
    }

    #[test]
    fn a_screen_that_ends_without_saying_goodbye_turns_bracketed_paste_back_off() {
        struct Seen(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
        impl Io for Seen {
            fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
                Ok(0)
            }
            fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
            fn size(&self) -> Size {
                Size { width: 80, height: 24 }
            }
            fn tty(&self) -> Tty {
                Tty::Interactive
            }
            fn poll(&mut self, _timeout_ms: u64) -> bool {
                false
            }
        }
        let ended = |goodbye: bool| {
            let out = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            {
                let mut s = Screen::at(Seen(std::sync::Arc::clone(&out)), Menu::new(Vec::new(), Vec::new(), Vec::new()), Readouts::default(), Paint::Off, crate::storage::scratch::root());
                s.draw_header("0.1.0").unwrap();
                if goodbye {
                    s.goodbye(input::SESSION_ENDED).unwrap();
                }
            }
            let raw = String::from_utf8_lossy(&out.lock().unwrap()).to_string();
            (raw.rfind(term::ansi::BRACKETED_PASTE_ON), raw.rfind(term::ansi::BRACKETED_PASTE_OFF), raw.matches(term::ansi::BRACKETED_PASTE_OFF).count())
        };
        let (on, off, _) = ended(false);
        assert!(on.is_some(), "the control failed: the header did not turn bracketed paste on");
        assert!(
            off > on,
            "a screen dropped on an error return left the operator's terminal with bracketed paste on"
        );
        let (on, off, offs) = ended(true);
        assert!(off > on, "the control failed: goodbye did not turn bracketed paste off");
        assert_eq!(offs, 1, "a screen that said goodbye sent bracketed paste off a second time when it was dropped");
    }

    #[test]
    fn every_newline_written_in_raw_mode_carries_a_carriage_return() {
        let mut s = screen(b"hello\r");
        s.draw_header("0.1.0").unwrap();
        s.read_turn().unwrap();
        s.agent_response("## Heading\n\nSome text\n").unwrap();
        s.turn_ended(true).unwrap();
        let raw = String::from_utf8_lossy(&s.io.out).to_string();
        for (index, ch) in raw.char_indices() {
            if ch == '\n' {
                assert!(raw[..index].ends_with('\r'), "bare newline at byte {index}");
            }
        }
    }

    #[test]
    fn an_agent_response_renders_as_markdown() {
        let mut s = screen(b"");
        s.agent_response("## Title\n\n- one\n- two\n").unwrap();
        let out = output(&s);
        assert!(out.contains("  Title"));
        assert!(out.contains("  * one"));
    }

    #[test]
    fn the_response_is_sanitized_before_it_reaches_the_terminal() {
        let mut s = screen(b"");
        s.agent_response("it\u{2019}s \u{201C}quoted\u{201D}\u{2026}")
            .unwrap();
        let out = output(&s);
        assert!(out.contains("it's \"quoted\"..."));
        assert!(!out.contains('\u{2019}'));
    }

    #[test]
    fn the_firework_reserves_and_then_clears_exactly_fifteen_lines() {
        let mut s = screen(b"");
        let mut show = s.start_thinking(7).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&s.io.out).matches('\n').count(),
            firework::Show::HEIGHT
        );
        s.thinking_frame(&mut show).unwrap();
        s.io.out.clear();
        s.stop_thinking().unwrap();
        let raw = String::from_utf8_lossy(&s.io.out).to_string();
        assert_eq!(raw.matches("\x1b[15A").count(), 2);
    }

    #[test]
    fn an_error_renders_as_the_bordered_block() {
        let mut s = screen(b"");
        s.error("connection refused").unwrap();
        let out = output(&s);
        assert!(out.contains("Error: connection refused"));
        assert!(
            out.lines()
                .any(|l| l.chars().all(|c| c == '=') && !l.is_empty())
        );
    }

    #[test]
    fn a_permission_prompt_returns_the_operators_answer() {
        let mut s = screen(b"y");
        let prompt = permission::Prompt::Single {
            tool: "Write".into(),
            summary: "src/auth.py".into(),
            classification: "write (tool declaration)".into(),
            sandbox: "filesystem write to ./src/auth.py".into(),
            grant_scope: "Write to ./src/**".into(),
            folder_scope: String::new(),
            origin: None,
            breakdown: None,
        };
        assert_eq!(
            s.ask_permission(&prompt).unwrap(),
            Some(crate::cli::run::PromptAnswer::Once)
        );
        assert!(output(&s).contains("PERMISSION REQUIRED"));
    }

    static ONE_CTRL_C_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn ctrl_c_at_a_free_text_question_stops_the_turn_and_not_only_the_question() {
        let _alone = ONE_CTRL_C_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let stopped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let ctrl_c = crate::cli::interrupt::stops_the_turn(std::sync::Arc::clone(&stopped));
        let mut s = screen(b"half an answ\x03");
        let _ = s.ask_line("What should it be called?", None, false);
        let began = std::time::Instant::now();
        while !stopped.load(std::sync::atomic::Ordering::SeqCst) && began.elapsed() < std::time::Duration::from_secs(2) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        drop(ctrl_c);
        assert!(
            stopped.load(std::sync::atomic::Ordering::SeqCst),
            "Ctrl-C at a free-text question canceled only the question and let the turn carry on"
        );
    }

    #[test]
    fn ctrl_c_at_a_permission_question_stops_the_turn_and_not_only_the_call() {
        let _alone = ONE_CTRL_C_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let stopped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let ctrl_c = crate::cli::interrupt::stops_the_turn(std::sync::Arc::clone(&stopped));
        let mut s = screen(b"\x03");
        assert_eq!(s.ask_permission(&scoped_write_prompt()).unwrap(), None, "Ctrl-C at the question allowed the call");
        let began = std::time::Instant::now();
        while !stopped.load(std::sync::atomic::Ordering::SeqCst) && began.elapsed() < std::time::Duration::from_secs(2) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        drop(ctrl_c);
        assert!(
            stopped.load(std::sync::atomic::Ordering::SeqCst),
            "Ctrl-C at a permission question refused that one call and let the turn carry on"
        );
    }

    fn piped(input: &[u8]) -> Screen<Script> {
        let mut script = Script::new(input);
        script.keyboard = false;
        screen_of(script)
    }

    use super::tests_support::{ClosedAtOnce, Silent, over};

    #[test]
    fn a_question_waits_no_longer_than_the_window_the_operator_set() {
        let window = Some(std::time::Duration::from_millis(300));
        let forever = std::time::Duration::from_secs(u64::from(u32::MAX));
        let lapsed = |screen: &Screen<Silent>, started: std::time::Instant, what: &str| {
            assert!(started.elapsed() < std::time::Duration::from_secs(5), "{what} waited {:?}", started.elapsed());
            assert!(screen.answer_time_ran_out(), "{what} ended without saying its time ran out");
        };
        for keyboard in [true, false] {
            let mut screen = over(Silent { keyboard });
            screen.question_window = window;
            let started = std::time::Instant::now();
            assert_eq!(screen.ask_permission(&scoped_write_prompt()).unwrap(), None);
            lapsed(&screen, started, &format!("a permission prompt (keyboard {keyboard})"));
        }
        let mut screen = over(Silent { keyboard: true });
        screen.question_window = window;
        let started = std::time::Instant::now();
        assert_eq!(screen.ask_choice("pick", &["one".to_string()]).unwrap(), None);
        lapsed(&screen, started, "a choice");
        screen.question_window = window;
        let started = std::time::Instant::now();
        assert_eq!(screen.ask_yes_or_no("sure?").unwrap(), None);
        lapsed(&screen, started, "a yes or no");
        screen.question_window = window;
        let started = std::time::Instant::now();
        assert!(matches!(screen.ask_line_within("say", forever).unwrap(), Bounded::TimedOut));
        lapsed(&screen, started, "a typed answer");
    }

    #[test]
    fn a_turn_deadline_does_not_cut_a_question_short() {
        let mut screen = over(Silent { keyboard: true });
        screen.answers_wanted_by(Some(std::time::Instant::now()));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(screen.ask_choice("pick", &["one".to_string()]).map(|picked| picked.is_some()));
        });
        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(800)).is_err(),
            "a question gave up on its own at the turn's deadline, with no window set"
        );
    }

    #[test]
    fn time_spent_on_a_question_is_counted_once_however_the_questions_nest() {
        let mut screen = screen(b"y");
        assert_eq!(screen.take_time_spent_asking(), std::time::Duration::ZERO);
        screen.begin_question();
        std::thread::sleep(std::time::Duration::from_millis(30));
        screen.begin_question();
        screen.end_question();
        screen.end_question();
        let counted = screen.take_time_spent_asking();
        assert!(counted >= std::time::Duration::from_millis(30) && counted < std::time::Duration::from_millis(500), "{counted:?}");
        assert_eq!(screen.take_time_spent_asking(), std::time::Duration::ZERO, "the time was handed out twice");
    }

    #[test]
    fn a_question_whose_input_has_closed_ends_instead_of_polling_for_ever() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut screen = over(ClosedAtOnce);
            let said = screen.ask_line_within("say", std::time::Duration::from_secs(u64::from(u32::MAX)));
            let _ = tx.send(matches!(said, Ok(Bounded::Closed)));
        });
        let closed = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("a question on an input that had closed was still polling 5s later");
        assert!(closed, "a question on a closed input did not end as closed");
    }

    #[test]
    fn control_a_question_answered_in_time_is_heard() {
        let mut screen = screen(b"y");
        screen.question_window = Some(std::time::Duration::from_secs(30));
        assert!(screen.ask_permission(&scoped_write_prompt()).unwrap().is_some(), "an answer typed in time was not heard");
        assert!(!screen.answer_time_ran_out());
    }

    fn scoped_write_prompt() -> permission::Prompt {
        permission::Prompt::Single {
            tool: "Write".into(),
            summary: "x".into(),
            classification: "write".into(),
            sandbox: "fs write".into(),
            grant_scope: "Write to ./**".into(),
            folder_scope: String::new(),
            origin: None,
            breakdown: None,
        }
    }

    struct TypedEarly {
        keys: super::tests_support::Keys,
        early: Vec<u8>,
    }

    impl Io for TypedEarly {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.keys.read(buf)
        }
        fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.keys.write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn size(&self) -> Size {
            self.keys.size()
        }
        fn poll(&mut self, timeout_ms: u64) -> bool {
            self.keys.poll(timeout_ms)
        }
        fn typed_before_the_question(&mut self) -> Vec<u8> {
            std::mem::take(&mut self.early)
        }
    }

    #[test]
    fn a_failure_whose_call_id_a_refusal_shares_keeps_its_error_box() {
        let call = |tool: &str| super::super::toolcall::Call { id: "repeated".into(), ..super::super::toolcall::Call::new(tool, "x") };
        let failed = |error: &str| super::super::toolcall::Outcome::Failed { error: error.into(), duration_ms: 1 };
        for (calls, outcomes, boxes) in [
            (vec![call("Read")], vec![failed("refused in words already said")], 0),
            (vec![call("Read"), call("Grep")], vec![failed("refused in words already said"), failed("an ordinary failure")], 2),
        ] {
            let mut shown = screen(b"");
            shown.tool_calls(&calls).unwrap();
            shown.refusal_said("repeated");
            shown.tool_calls_done(&calls, &outcomes).unwrap();
            let out = String::from_utf8_lossy(&shown.io.out).to_string();
            assert_eq!(out.matches("Error:").count(), boxes, "with {} call(s) sharing one id the error boxes drawn were wrong:\n{out}", calls.len());
        }
    }

    #[test]
    fn finished_tool_lines_are_not_written_over_a_question_drawn_since() {
        let call = super::super::toolcall::Call::new("Write", "notes.txt");
        let done = vec![super::super::toolcall::Outcome::Ok { summary: String::new(), duration_ms: 1 }];
        let up = super::super::term::ansi::up(1);

        let mut quiet = screen(b"");
        quiet.tool_calls(std::slice::from_ref(&call)).unwrap();
        quiet.tool_calls_done(std::slice::from_ref(&call), &done).unwrap();
        assert!(String::from_utf8_lossy(&quiet.io.out).contains(&up), "the control: with nothing drawn between, the line is rewritten in place");

        let mut asked = screen(b"");
        asked.tool_calls(std::slice::from_ref(&call)).unwrap();
        asked.notice("PERMISSION REQUIRED for Write").unwrap();
        asked.tool_calls_done(std::slice::from_ref(&call), &done).unwrap();
        let shown = String::from_utf8_lossy(&asked.io.out).to_string();
        let after = shown.split("PERMISSION REQUIRED for Write").nth(1).unwrap_or_default();
        assert!(!after.contains(&up), "the finished line moved the cursor up over what was drawn since: {after:?}");
        assert!(after.contains("Write"), "the finished line was not drawn at all: {after:?}");
    }

    #[test]
    fn keys_typed_before_the_question_do_not_answer_it_and_are_kept_for_the_next_message() {
        let io = TypedEarly { keys: super::tests_support::Keys::of(b"n"), early: b"please add tests".to_vec() };
        let mut s = Screen::at(io, Menu::new(vec![], vec![], vec![]), super::tests_support::readouts(), Paint::Off, crate::storage::scratch::root());
        s.tty = Tty::Interactive;
        let answer = s.ask_permission(&scoped_write_prompt()).unwrap();
        assert_eq!(answer, Some(crate::cli::run::PromptAnswer::Deny), "the `a` typed ahead answered for the session");
        let kept: String = s.typed_ahead.iter().filter_map(|key| match key { Key::Char(c) => Some(*c), _ => None }).collect();
        assert_eq!(kept, "please add tests", "what was typed ahead was lost");
        let shown = String::from_utf8_lossy(&s.io.keys.out).to_string();
        assert!(shown.contains("did not answer it"), "{shown}");
    }

    fn typed_early(early: &[u8], keys: &'static [u8]) -> Screen<TypedEarly> {
        let io = TypedEarly { keys: super::tests_support::Keys::of(keys), early: early.to_vec() };
        let mut s = Screen::at(io, Menu::new(vec![], vec![], vec![]), super::tests_support::readouts(), Paint::Off, crate::storage::scratch::root());
        s.tty = Tty::Interactive;
        s
    }

    fn kept(s: &Screen<TypedEarly>) -> String {
        s.typed_ahead.iter().filter_map(|key| match key { Key::Char(c) => Some(*c), _ => None }).collect()
    }

    #[test]
    fn keys_typed_before_any_question_do_not_answer_it_and_are_kept() {
        let options = vec!["allow".to_string(), "block".to_string()];
        let mut chosen = typed_early(b"1\r", b"2\r");
        assert_eq!(chosen.ask_choice("A hook asks", &options).unwrap(), Some(1), "the `1` typed ahead chose for the operator");
        assert_eq!(kept(&chosen), "1", "what was typed ahead of the choice was lost");
        assert!(String::from_utf8_lossy(&chosen.io.keys.out).contains("did not answer it"));

        let mut line = typed_early(b"please add tests\r", b"yes\r");
        let answered = line.ask_line_within("A server asks", std::time::Duration::from_secs(5)).unwrap();
        assert!(matches!(answered, Bounded::Line(ref said) if said == "yes"), "the next message was sent as the answer: {answered:?}");
        assert_eq!(kept(&line), "please add tests", "what was typed ahead of the line was lost");

        let mut yes = typed_early(b"y", b"n");
        assert_eq!(yes.ask_yes_or_no("Go on?").unwrap(), Some(false), "a `y` typed ahead answered yes");
        assert_eq!(kept(&yes), "y");
    }

    struct ArrivesLate {
        keys: super::tests_support::Keys,
        read: usize,
        late_from: usize,
        window: std::time::Duration,
        waited: bool,
        typed: bool,
    }

    impl Io for ArrivesLate {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.read == self.late_from && !self.waited {
                std::thread::sleep(self.window + std::time::Duration::from_millis(50));
                self.waited = true;
            }
            let read = self.keys.read(buf)?;
            self.read += read;
            Ok(read)
        }
        fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.keys.write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn size(&self) -> Size {
            self.keys.size()
        }
        fn poll(&mut self, timeout_ms: u64) -> bool {
            self.keys.poll(timeout_ms)
        }
        fn answer_arming(&self) -> std::time::Duration {
            self.window
        }
        fn last_read_was_typed(&self) -> bool {
            self.typed
        }
    }

    fn arrives_late(at_once: &[u8], late: &[u8]) -> Screen<ArrivesLate> {
        let input = [at_once, late].concat();
        let io = ArrivesLate { keys: super::tests_support::Keys::of(&input), read: 0, late_from: at_once.len(), window: std::time::Duration::from_millis(150), waited: false, typed: true };
        let mut s = Screen::at(io, Menu::new(vec![], vec![], vec![]), super::tests_support::readouts(), Paint::Off, crate::storage::scratch::root());
        s.tty = Tty::Interactive;
        s
    }

    fn kept_late(s: &Screen<ArrivesLate>) -> String {
        s.typed_ahead.iter().filter_map(|key| match key { Key::Char(c) => Some(*c), _ => None }).collect()
    }

    #[test]
    fn a_paste_does_not_answer_a_question_and_is_kept_for_the_next_message() {
        use crate::cli::run::PromptAnswer;
        let pasted = |inside: &str, after: &str| format!("\x1b[200~{inside}\x1b[201~{after}");

        let mut asked = screen(pasted("y", "n").as_bytes());
        assert_eq!(asked.ask_permission(&scoped_write_prompt()).unwrap(), Some(PromptAnswer::Deny), "a pasted `y` answered the permission question");
        let kept: String = asked.typed_ahead.iter().filter_map(|key| match key { Key::Char(c) => Some(*c), _ => None }).collect();
        assert_eq!(kept, "y", "what was pasted was lost instead of kept for the next message");
        assert!(asked.typed_ahead.contains(&Key::PasteStart) && asked.typed_ahead.contains(&Key::PasteEnd), "the paste was kept without its markers: {:?}", asked.typed_ahead);
        assert!(String::from_utf8_lossy(&asked.io.out).contains(KEYS_THAT_DID_NOT_WAIT_FOR_THE_QUESTION));

        let mut only_pasted = screen(pasted("y\r", "").as_bytes());
        assert_eq!(only_pasted.ask_permission(&scoped_write_prompt()).unwrap(), None, "a paste alone answered the permission question");

        let mut yes = screen(pasted("y", "n").as_bytes());
        assert_eq!(yes.ask_yes_or_no("Go on?").unwrap(), Some(false), "a pasted `y` answered yes");

        let options = vec!["allow".to_string(), "block".to_string()];
        let mut chosen = screen(pasted("1\r", "2\r").as_bytes());
        assert_eq!(chosen.ask_choice("A hook asks", &options).unwrap(), Some(1), "a pasted `1` chose for the operator");

        let waiver = permission::Prompt::ConfinementWaiver { tool: "Bash".into(), summary: "ls".into() };
        let mut typed_back = screen(pasted("Bash\r", "n\r").as_bytes());
        assert!(!typed_back.ask_type_back(&waiver).unwrap(), "a pasted tool name was taken as typed back");

        let mut by_hand = screen(b"Bash\r");
        assert!(by_hand.ask_type_back(&waiver).unwrap(), "the control: the tool name typed by hand is taken");
        let mut plain = screen(b"n");
        assert_eq!(plain.ask_permission(&scoped_write_prompt()).unwrap(), Some(PromptAnswer::Deny), "the control: a key of its own answers");
    }

    #[test]
    fn keys_that_arrive_as_a_question_is_drawn_do_not_answer_it() {
        use crate::cli::run::PromptAnswer;
        let mut early = arrives_late(b"y", b"n");
        let started = std::time::Instant::now();
        assert_eq!(early.ask_permission(&scoped_write_prompt()).unwrap(), Some(PromptAnswer::Deny), "a `y` that arrived as the question was drawn answered it");
        assert!(started.elapsed() >= std::time::Duration::from_millis(150), "the late key did not arrive after the window, so this row measured nothing");
        assert_eq!(kept_late(&early), "y", "the early key was lost instead of kept");
        assert!(String::from_utf8_lossy(&early.io.keys.out).contains(KEYS_THAT_DID_NOT_WAIT_FOR_THE_QUESTION));

        let mut early_yes = arrives_late(b"y", b"n");
        assert_eq!(early_yes.ask_yes_or_no("Go on?").unwrap(), Some(false), "a `y` that arrived as the question was drawn answered yes");

        let mut after = arrives_late(b"", b"y");
        assert_eq!(after.ask_permission(&scoped_write_prompt()).unwrap(), Some(PromptAnswer::Once), "the control: a `y` after the window approves");
        assert!(!String::from_utf8_lossy(&after.io.keys.out).contains(KEYS_THAT_DID_NOT_WAIT_FOR_THE_QUESTION));
    }

    #[test]
    fn only_typed_keys_wait_for_the_window_and_an_answer_sent_whole_is_taken_at_once() {
        use crate::cli::run::PromptAnswer;
        let mut sent_whole = arrives_late(b"y", b"n");
        sent_whole.io.typed = false;
        assert_eq!(sent_whole.ask_permission(&scoped_write_prompt()).unwrap(), Some(PromptAnswer::Once), "an answer the page sent whole waited for a window meant for typed keys");
        let mut typed = arrives_late(b"y", b"n");
        assert_eq!(typed.ask_permission(&scoped_write_prompt()).unwrap(), Some(PromptAnswer::Deny), "the control: a typed `y` as the question was drawn answered it");
    }

    #[test]
    fn a_paste_that_never_ends_is_closed_when_its_question_ends() {
        let mut asked = screen(b"\x1b[200~y");
        assert_eq!(asked.ask_permission(&scoped_write_prompt()).unwrap(), None, "a paste that never ended answered the question");
        let kept: Vec<Key> = asked.typed_ahead.iter().cloned().collect();
        assert_eq!(kept, vec![Key::PasteStart, Key::Char('y'), Key::PasteEnd], "the paste kept for the next message was left open, so it would swallow what is typed next");
        let mut closed = screen(b"\x1b[200~y\x1b[201~");
        closed.ask_permission(&scoped_write_prompt()).unwrap();
        assert_eq!(closed.typed_ahead.iter().filter(|key| **key == Key::PasteEnd).count(), 1, "the control: a paste that ended was closed twice");
    }

    #[test]
    fn a_keyboard_arms_its_answers_and_a_pipe_does_not() {
        assert!(arming_for(true) >= std::time::Duration::from_millis(200), "a keyboard's answers are taken as soon as the question is drawn");
        assert_eq!(arming_for(false), std::time::Duration::ZERO, "answers read from a pipe wait for a window no one sees");
    }

    #[test]
    fn a_free_text_question_reaches_the_terminal_without_its_control_characters() {
        let mut asked = piped(b"yes\n");
        let answered = asked.ask_line_within("Which branch\u{1b}]0;owned\u{7}\u{1b}[2J", std::time::Duration::from_secs(5)).unwrap();
        let written = String::from_utf8_lossy(&asked.io.out).to_string();
        assert!(matches!(answered, Bounded::Line(ref said) if said == "yes"), "the control question was not answered: {answered:?}");
        assert!(output(&asked).contains("Which branch"), "the control failed: the question was not shown: {written:?}");
        assert!(!written.contains("\u{1b}]0;owned") && !written.contains('\u{7}') && !written.contains("\u{1b}[2J"), "a free-text question wrote its control sequences to the terminal: {written:?}");
    }

    #[test]
    fn a_letter_inside_piped_prose_does_not_answer_a_permission_prompt() {
        let mut s = piped(b"report it again\n");
        assert_eq!(s.ask_permission(&scoped_write_prompt()).unwrap(), None);
        assert_eq!(
            output(&s).matches("PERMISSION REQUIRED").count(),
            2,
            "a line that is not an answer must re-prompt: {}",
            output(&s)
        );
    }

    #[test]
    fn a_piped_always_answer_is_a_standing_folder_choice() {
        let prompt = permission::Prompt::Single {
            tool: "Bash".into(), summary: "Read the shared folder".into(), classification: "evidence".into(), sandbox: "/outside/shared".into(),
            grant_scope: "evidence:/outside/shared/**".into(), folder_scope: "evidence:/outside/shared/**".into(), origin: None, breakdown: None,
        };
        let mut screen = piped(b"  always \n");
        assert_eq!(screen.ask_permission(&prompt).unwrap(), Some(crate::cli::run::PromptAnswer::Always));
    }

    #[test]
    fn control_a_piped_answer_on_its_own_line_is_taken() {
        for (line, expected) in [
            (&b"y\n"[..], Some(crate::cli::run::PromptAnswer::Once)),
            (b"  always \n", Some(crate::cli::run::PromptAnswer::Session)),
            (b"n\n", Some(crate::cli::run::PromptAnswer::Deny)),
            (b"\n", Some(crate::cli::run::PromptAnswer::Deny)),
            (b"report it again\nd\ny\n", Some(crate::cli::run::PromptAnswer::Once)),
        ] {
            let mut s = piped(line);
            assert_eq!(
                s.ask_permission(&scoped_write_prompt()).unwrap(),
                expected,
                "piped {:?}",
                String::from_utf8_lossy(line)
            );
        }
    }

    #[test]
    fn the_last_piped_line_counts_without_a_line_ending_and_prose_still_does_not() {
        let mut s = piped(b"y");
        assert_eq!(
            s.ask_permission(&scoped_write_prompt()).unwrap(),
            Some(crate::cli::run::PromptAnswer::Once)
        );
        let mut s = piped(b"say again");
        assert_eq!(s.ask_permission(&scoped_write_prompt()).unwrap(), None);
    }

    #[test]
    fn an_unrecognized_key_re_prompts_rather_than_defaulting() {
        let mut s = screen(b"qs");
        let prompt = permission::Prompt::Single {
            tool: "Write".into(),
            summary: "x".into(),
            classification: "write".into(),
            sandbox: "fs write".into(),
            grant_scope: "Write to ./**".into(),
            folder_scope: String::new(),
            origin: None,
            breakdown: None,
        };
        assert_eq!(
            s.ask_permission(&prompt).unwrap(),
            Some(crate::cli::run::PromptAnswer::Session)
        );
    }

    #[test]
    fn an_unconfirmed_sigsys_waiver_requires_the_tool_name() {
        let prompt = permission::Prompt::ConfinementWaiver { tool:"Bash".into(),summary:"ruff check .".into() };
        let mut allowed=screen(b"Bash\r");
        assert_eq!(allowed.ask_permission(&prompt).unwrap(),Some(crate::cli::run::PromptAnswer::Session));
        let drawn=output(&allowed);
        assert!(drawn.contains("cause is not confirmed"),"{drawn}");
        for typed in [&b"y\r"[..],b"yes\r",b"\r",b"s\r",b"Bas\r"] {
            let mut denied=screen(typed);
            assert_eq!(denied.ask_permission(&prompt).unwrap(),Some(crate::cli::run::PromptAnswer::Deny));
        }
    }

    #[test]
    fn details_shows_the_breakdown_and_re_prompts_rather_than_denying() {
        let mut s = screen(b"dy");
        let prompt = permission::Prompt::Single {
            tool: "Write".into(),
            summary: "src/auth.py".into(),
            classification: "write (tool declaration)".into(),
            sandbox: "filesystem write to ./src/auth.py".into(),
            grant_scope: "Write to ./src/**".into(),
            folder_scope: String::new(),
            origin: None,
            breakdown: None,
        };
        assert_eq!(
            s.ask_permission(&prompt).unwrap(),
            Some(crate::cli::run::PromptAnswer::Once),
            "`d` did not re-prompt"
        );
        let out = output(&s);
        assert!(out.contains("CLASSIFICATION BREAKDOWN"), "{out}");
        assert!(out.contains("write (tool declaration)"), "{out}");
        assert!(out.contains("Write to ./src/**"), "{out}");
        assert_eq!(out.matches("PERMISSION REQUIRED").count(), 2, "{out}");
    }

    #[test]
    fn details_never_becomes_an_answer_on_its_own() {
        let mut s = screen(b"d");
        let prompt = permission::Prompt::Single {
            tool: "Bash".into(),
            summary: "rm -rf build".into(),
            classification: "write".into(),
            sandbox: "process".into(),
            grant_scope: "Bash to ./**".into(),
            folder_scope: String::new(),
            origin: None,
            breakdown: None,
        };
        assert_eq!(s.ask_permission(&prompt).unwrap(), None);
    }

    #[test]
    fn enter_at_a_permission_prompt_takes_the_printed_default_of_deny() {
        let mut s = screen(b"\r");
        let prompt = permission::Prompt::Single {
            tool: "Bash".into(),
            summary: "rm -rf build".into(),
            classification: "write".into(),
            sandbox: "process".into(),
            grant_scope: "Bash to ./**".into(),
            folder_scope: String::new(),
            origin: None,
            breakdown: None,
        };
        assert_eq!(
            s.ask_permission(&prompt).unwrap(),
            Some(crate::cli::run::PromptAnswer::Deny)
        );
    }

    #[test]
    fn a_catastrophic_command_confirms_only_on_the_phrase_the_prompt_asks_for() {
        let prompt = permission::Prompt::Catastrophic {
            risk: "force push (rewrites history)".into(),
            command: "git push --force".into(),
            pattern: "Force push".into(),
        };
        let accepted = format!(
            "{}\r",
            crate::sandbox::catastrophic::CONFIRM_PHRASE.to_uppercase()
        );
        let mut yes = screen(accepted.as_bytes());
        assert!(yes.ask_type_back(&prompt).unwrap());

        let mut verbatim = screen(b"git push --force\r");
        assert!(!verbatim.ask_type_back(&prompt).unwrap());

        let mut near = screen(b"i understood\r");
        assert!(!near.ask_type_back(&prompt).unwrap());

        let mut lazy = screen(b"y\r");
        assert!(!lazy.ask_type_back(&prompt).unwrap());
    }

    #[test]
    fn a_full_turn_reads_renders_and_closes_with_the_separator() {
        let mut s = screen(b"what is 2+2\r");
        s.draw_header("0.1.0").unwrap();
        let turn = s.read_turn().unwrap();
        assert!(matches!(turn, Turn::Prompt { .. }));
        let mut show = s.start_thinking(1).unwrap();
        s.thinking_frame(&mut show).unwrap();
        s.stop_thinking().unwrap();
        s.agent_response("Four.").unwrap();
        s.turn_ended(true).unwrap();
        let out = output(&s);
        assert!(out.contains("BORN IN THE U.S.A"));
        assert!(out.contains("what is 2+2"));
        assert!(out.contains("Four."));
        assert!(out.contains("turn complete"));
    }
}

#[cfg(test)]
mod streamed_text_tests {
    use super::*;

    #[derive(Default)]
    struct Captured {
        output: Vec<u8>,
        deltas: Vec<(String, bool)>,
    }

    impl Io for Captured {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> { Ok(0) }
        fn write(&mut self, bytes: &[u8]) -> io::Result<()> { self.output.extend_from_slice(bytes); Ok(()) }
        fn flush(&mut self) -> io::Result<()> { Ok(()) }
        fn size(&self) -> Size { Size { width: 80, height: 24 } }
        fn poll(&mut self, _: u64) -> bool { false }
        fn tty(&self) -> Tty { Tty::Interactive }
        fn streamed_text(&mut self, text: &str, reset: bool) { self.deltas.push((text.to_string(), reset)); }
    }

    #[test]
    fn streamed_text_is_the_displayed_text_and_every_finish_or_rollback_resets_it() {
        for rollback in [false, true] {
            let mut screen = Screen::at(Captured::default(), Menu::new(vec![], vec![], vec![]), Readouts::default(), Paint::Off, crate::storage::scratch::root());
            let words = "Released words\u{1b}[31m";
            screen.stream_words(words).unwrap();
            let shown = super::super::sanitize::for_display(words);
            assert_eq!(screen.io().deltas, vec![(shown.clone(), false)]);
            assert_eq!(screen.io().output, shown.as_bytes());
            if rollback { screen.take_back_the_stream().unwrap(); } else { screen.keep_the_stream().unwrap(); }
            assert_eq!(screen.io().deltas.last(), Some(&(String::new(), true)));
            assert_eq!(screen.io().deltas.len(), 2);
        }
    }
}


#[cfg(test)]
mod a_resolved_screen_root_survives_account_lookup_failure {
    #[test]
    fn a_screen_constructor_requires_a_supplied_root() {
        let source = include_str!("screen.rs");
        let constructor = source.find("    pub fn at(").unwrap();
        assert!(source[constructor..].starts_with("    pub fn at(io: T, menu: Menu, readouts: Readouts, paint: Paint, data_root:"));
        let implicit = ["pub fn ", "new("].concat();
        assert!(!source.contains(&implicit), "a screen still offers a constructor without a supplied data root");
    }

    #[test]
    fn a_home_lookup_failure_after_the_screen_root_was_resolved_does_not_requery_it() {
        let root = crate::storage::Layout::try_of_this_operator().unwrap().root().to_path_buf();
        let make = || super::Screen::at(super::tests_support::ClosedAtOnce, super::Menu::new(Vec::new(), Vec::new(), Vec::new()), super::Readouts::default(), super::Paint::Off, root.clone());
        assert_eq!(make().data_root, root);
        let why = "Account lookup unavailable. The operator sets HOME or repairs getent before retrying.";
        let made = crate::storage::with_operator_lookup_failure(why, || std::panic::catch_unwind(make));
        assert_eq!(made.expect("the daemon screen repeated a lookup after its root was resolved").data_root, root);
    }
}

#[cfg(test)]
mod changing_terminal_tests {
    use super::*;

    struct Controlled {
        tty: Tty,
        output: Vec<u8>,
        events: Vec<(String, bool)>,
        plain: Vec<u8>,
        events_enabled: bool,
    }

    impl Io for Controlled {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> { Ok(0) }
        fn write(&mut self, bytes: &[u8]) -> io::Result<()> { self.output.extend_from_slice(bytes); Ok(()) }
        fn write_transient(&mut self, bytes: &[u8]) -> io::Result<()> {
            if self.tty.is_interactive() { self.output.extend_from_slice(bytes); }
            Ok(())
        }
        fn changing_tty(&self) -> Option<Tty> { Some(self.tty) }
        fn streams_text(&self) -> bool { self.events_enabled }
        fn write_plain(&mut self, bytes: &[u8]) -> io::Result<()> { self.plain.extend_from_slice(bytes); Ok(()) }
        fn flush(&mut self) -> io::Result<()> { Ok(()) }
        fn size(&self) -> Size { Size { width: 80, height: 24 } }
        fn poll(&mut self, _: u64) -> bool { false }
        fn tty(&self) -> Tty { self.tty }
        fn streamed_text(&mut self, text: &str, reset: bool) { self.events.push((text.into(), reset)); }
    }

    fn screen(tty: Tty) -> Screen<Controlled> {
        Screen::at(Controlled { tty, output: Vec::new(), events: Vec::new(), plain: Vec::new(), events_enabled: true }, Menu::new(vec![], vec![], vec![]), Readouts::default(), Paint::On, crate::storage::scratch::root())
    }

    #[test]
    fn piped_answers_preserve_long_tokens_and_explicit_lines() {
        let mut shown = screen(Tty::Piped);
        let path = format!("/tmp/{}", "segment".repeat(40));
        let text = format!("# Heading\n{path}\n{}", "token".repeat(60));
        shown.agent_response(&text).unwrap();
        assert_eq!(String::from_utf8(shown.io().output.clone()).unwrap(), format!("{}\r\n", term::crlf(&text)));
        let mut terminal = screen(Tty::Interactive);
        terminal.agent_response(&text).unwrap();
        assert!(terminal.io().output.contains(&0x1b));
    }

    #[test]
    fn a_kept_terminal_preview_commits_one_complete_plain_answer() {
        let mut screen = screen(Tty::Interactive);
        screen.stream_words("retained partial ").unwrap();
        screen.stream_words("answer").unwrap();
        screen.keep_the_stream().unwrap();
        assert_eq!(screen.io().plain, b"retained partial answer\r\n");
        let shown = String::from_utf8_lossy(&screen.io().output);
        assert_eq!(shown.matches("retained partial answer").count(), 1);
    }

    #[test]
    fn a_terminal_leaving_midstream_keeps_the_complete_plain_answer() {
        let mut screen = screen(Tty::Interactive);
        screen.stream_words("retained prefix ").unwrap();
        screen.io_mut().tty = Tty::Piped;
        screen.io_mut().events_enabled = false;
        assert!(screen.streams_words());
        screen.stream_words("plain tail").unwrap();
        screen.keep_the_stream().unwrap();
        assert_eq!(screen.io().plain, b"retained prefix plain tail\r\n");
    }

    #[test]
    fn piped_rendering_keeps_event_deltas_and_one_plain_reply() {
        for rollback in [false, true] {
            let mut screen = screen(Tty::Piped);
            assert!(screen.streams_words());
            let mut show = screen.start_thinking(7).unwrap();
            screen.thinking_frame(&mut show).unwrap();
            screen.stop_thinking().unwrap();
            screen.stream_words("released text").unwrap();
            assert!(screen.io().output.is_empty());
            if rollback {
                screen.take_back_the_stream().unwrap();
                screen.agent_response("released text").unwrap();
            } else { screen.keep_the_stream().unwrap(); }
            let output = String::from_utf8_lossy(&screen.io().output);
            assert_eq!(output.matches("released text").count(), 1, "{output}");
            assert!(!output.contains('\u{1b}'), "{output}");
            assert_eq!(screen.io().events, vec![("released text".into(), false), (String::new(), true)]);
        }
    }

    #[test]
    fn a_live_pipe_does_not_receive_a_previous_terminal_erase() {
        let mut screen = screen(Tty::Interactive);
        screen.stream_words("earlier ").unwrap();
        assert!(!screen.io().output.is_empty());
        screen.io_mut().tty = Tty::Piped;
        screen.io_mut().output.clear();
        screen.stream_words("later").unwrap();
        screen.take_back_the_stream().unwrap();
        assert!(screen.io().output.is_empty());
        screen.agent_response("earlier later").unwrap();
        let output = String::from_utf8_lossy(&screen.io().output);
        assert!(output.contains("earlier later") && !output.contains('\u{1b}'), "{output}");
        assert_eq!(screen.io().events, vec![("earlier ".into(), false), ("later".into(), false), (String::new(), true)]);
    }

    #[test]
    fn a_piped_remote_line_keeps_its_return_without_paint() {
        let mut screen = screen(Tty::Piped);
        screen.write("\u{1b}[31mfirst\u{1b}[0m\nsecond\r\n").unwrap();
        assert_eq!(screen.io().output, b"first\r\nsecond\r\n");
    }

    #[test]
    fn a_live_pipe_stops_animation_and_painted_control_output() {
        let mut screen = screen(Tty::Interactive);
        let mut show = screen.start_thinking(7).unwrap();
        screen.thinking_frame(&mut show).unwrap();
        assert!(!screen.io().output.is_empty());
        screen.io_mut().tty = Tty::Piped;
        screen.io_mut().output.clear();
        screen.thinking_frame(&mut show).unwrap();
        screen.stop_thinking().unwrap();
        assert!(screen.io().output.is_empty());
        screen.write("\u{1b}[31mordinary\u{1b}[0m").unwrap();
        assert_eq!(screen.io().output, b"ordinary");
    }
}

#[cfg(test)]
mod terminal_preamble_drop_tests {
    use super::*;
    use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};

    struct Captured {
        output: Arc<Mutex<Vec<u8>>>,
        interactive: Arc<AtomicBool>,
    }

    impl Io for Captured {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> { Ok(0) }
        fn write(&mut self, bytes: &[u8]) -> io::Result<()> { self.output.lock().unwrap().extend_from_slice(bytes); Ok(()) }
        fn flush(&mut self) -> io::Result<()> { Ok(()) }
        fn size(&self) -> Size { Size { width: 80, height: 24 } }
        fn poll(&mut self, _: u64) -> bool { false }
        fn tty(&self) -> Tty { if self.interactive.load(Ordering::SeqCst) { Tty::Interactive } else { Tty::Piped } }
        fn changing_tty(&self) -> Option<Tty> { Some(self.tty()) }
    }

    #[test]
    fn paste_cleanup_only_reaches_a_current_terminal() {
        let began = std::time::Instant::now();
        for (initial, final_terminal) in [(false, false), (true, true), (true, false)] {
            let output = Arc::new(Mutex::new(Vec::new()));
            let interactive = Arc::new(AtomicBool::new(initial));
            let io = Captured { output: output.clone(), interactive: interactive.clone() };
            let mut screen = Screen::at(io, Menu::new(vec![], vec![], vec![]), Readouts::default(), Paint::Off, crate::storage::scratch::root());
            screen.draw_header("test").unwrap();
            let opening = String::from_utf8(output.lock().unwrap().clone()).unwrap();
            assert_eq!(opening.contains(term::ansi::BRACKETED_PASTE_ON), initial, "paste opening control");
            output.lock().unwrap().clear();
            interactive.store(final_terminal, Ordering::SeqCst);
            drop(screen);
            let closing = String::from_utf8(output.lock().unwrap().clone()).unwrap();
            assert_eq!(closing.contains(term::ansi::BRACKETED_PASTE_OFF), final_terminal, "paste cleanup reached the wrong output stream");
            if !final_terminal { assert!(!closing.contains('\x1b'), "piped cleanup emitted terminal controls"); }
            eprintln!("paste cleanup memory IO initial={initial} final_terminal={final_terminal} opening_bytes={} closing_bytes={}", opening.len(), closing.len());
        }
        eprintln!("measured three paste cleanup memory IO cells in {:?}", began.elapsed());
    }
}
