use std::io;
use std::os::fd::{AsRawFd, RawFd};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tty {
    Interactive,
    Piped,
}

impl Tty {
    pub fn detect() -> Tty {
        Tty::of_fd(io::stdin().as_raw_fd())
    }

    pub fn of_fd(fd: RawFd) -> Tty {
        if unsafe { libc::isatty(fd) } == 1 {
            Tty::Interactive
        } else {
            Tty::Piped
        }
    }

    pub fn is_interactive(self) -> bool {
        self == Tty::Interactive
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub width: usize,
    pub height: usize,
}

pub const FALLBACK_SIZE: Size = Size {
    width: 80,
    height: 24,
};

impl Size {
    pub fn current() -> Size {
        Size::of_fd(io::stdout().as_raw_fd())
    }

    pub fn of_fd(fd: RawFd) -> Size {
        let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &raw mut ws) };
        if rc != 0 || ws.ws_col == 0 || ws.ws_row == 0 {
            return FALLBACK_SIZE;
        }
        Size {
            width: ws.ws_col as usize,
            height: ws.ws_row as usize,
        }
    }
}

pub struct RawMode {
    fd: RawFd,
    saved: libc::termios,
    active: bool,
}

impl RawMode {
    pub fn enable(fd: RawFd) -> Option<RawMode> {
        if Tty::of_fd(fd) != Tty::Interactive {
            return None;
        }
        let mut saved: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(fd, &raw mut saved) } != 0 {
            return None;
        }
        let mut raw = saved;
        raw.c_iflag &= !(libc::IGNBRK
            | libc::BRKINT
            | libc::PARMRK
            | libc::ISTRIP
            | libc::INLCR
            | libc::IGNCR
            | libc::ICRNL
            | libc::IXON);
        raw.c_oflag &= !libc::OPOST;
        raw.c_lflag &= !(libc::ECHO | libc::ECHONL | libc::ICANON | libc::ISIG | libc::IEXTEN);
        raw.c_cflag &= !(libc::CSIZE | libc::PARENB);
        raw.c_cflag |= libc::CS8;
        raw.c_cc[libc::VMIN] = 1;
        raw.c_cc[libc::VTIME] = 0;
        restored_on_panic().lock().unwrap_or_else(|e| e.into_inner()).push((fd, saved));
        restore_before_a_panic_ends_the_process();
        restore_before_a_signal_ends_the_process(fd, saved);
        if unsafe { libc::tcsetattr(fd, libc::TCSADRAIN, &raw const raw) } != 0 {
            forget_on_panic(fd);
            return None;
        }
        Some(RawMode {
            fd,
            saved,
            active: true,
        })
    }

    pub fn restore(&mut self) {
        if !self.active {
            return;
        }
        unsafe { libc::tcsetattr(self.fd, libc::TCSADRAIN, &raw const self.saved) };
        forget_on_panic(self.fd);
        self.active = false;
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn ctrl_c_signals(&self, on: bool) -> bool {
        if !self.active {
            return false;
        }
        let mut now: libc::termios = self.saved;
        // SAFETY: tcgetattr and tcsetattr on the descriptor this mode was enabled on,
        // with a termios read from it a line above.
        unsafe {
            if libc::tcgetattr(self.fd, &raw mut now) != 0 {
                return false;
            }
            match on {
                true => now.c_lflag |= libc::ISIG,
                false => now.c_lflag &= !libc::ISIG,
            }
            libc::tcsetattr(self.fd, libc::TCSANOW, &raw const now) == 0
        }
    }
}

fn restored_on_panic() -> &'static std::sync::Mutex<Vec<(RawFd, libc::termios)>> {
    static HELD: std::sync::Mutex<Vec<(RawFd, libc::termios)>> = std::sync::Mutex::new(Vec::new());
    &HELD
}

fn forget_on_panic(fd: RawFd) {
    let mut held = restored_on_panic().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(at) = held.iter().rposition(|(held_fd, _)| *held_fd == fd) {
        held.remove(at);
    }
}

fn before_raw_mode() -> &'static std::sync::OnceLock<(RawFd, libc::termios)> {
    static HELD: std::sync::OnceLock<(RawFd, libc::termios)> = std::sync::OnceLock::new();
    &HELD
}

pub(crate) extern "C" fn give_the_terminal_back_then_end(signal: libc::c_int) {
    if let Some((fd, saved)) = before_raw_mode().get() {
        // SAFETY: tcsetattr is async-signal-safe, and the termios was read from this descriptor before raw mode.
        unsafe { libc::tcsetattr(*fd, libc::TCSANOW, saved) };
    }
    // SAFETY: signal and raise are async-signal-safe; the default action ends the process as the signal asked.
    unsafe {
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
}

fn restore_before_a_signal_ends_the_process(fd: RawFd, saved: libc::termios) {
    if before_raw_mode().set((fd, saved)).is_err() {
        return;
    }
    // SAFETY: the action is zeroed, then given a handler that calls only async-signal-safe functions;
    // SIGQUIT's current disposition is read into a zeroed sigaction first and an ignored one is kept.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = give_the_terminal_back_then_end as extern "C" fn(libc::c_int) as usize;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut());
        libc::sigaction(libc::SIGHUP, &action, std::ptr::null_mut());
        let mut quit: libc::sigaction = std::mem::zeroed();
        libc::sigaction(libc::SIGQUIT, std::ptr::null(), &mut quit);
        if quit.sa_sigaction != libc::SIG_IGN {
            libc::sigaction(libc::SIGQUIT, &action, std::ptr::null_mut());
        }
    }
}

fn restore_before_a_panic_ends_the_process() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if let Ok(mut held) = restored_on_panic().try_lock() {
                for (fd, saved) in held.drain(..).rev() {
                    unsafe { libc::tcsetattr(fd, libc::TCSADRAIN, &raw const saved) };
                }
            }
            previous(info);
        }));
    });
}

impl Drop for RawMode {
    fn drop(&mut self) {
        self.restore();
    }
}

pub fn crlf(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let mut prev = '\0';
    for ch in text.chars() {
        if ch == '\n' && prev != '\r' {
            out.push('\r');
        }
        out.push(ch);
        prev = ch;
    }
    out
}

pub mod ansi {
    pub fn up(n: usize) -> String {
        if n == 0 {
            String::new()
        } else {
            format!("\x1b[{n}A")
        }
    }

    pub fn down(n: usize) -> String {
        if n == 0 {
            String::new()
        } else {
            format!("\x1b[{n}B")
        }
    }

    pub fn right(n: usize) -> String {
        if n == 0 {
            String::new()
        } else {
            format!("\x1b[{n}C")
        }
    }

    pub fn left(n: usize) -> String {
        if n == 0 {
            String::new()
        } else {
            format!("\x1b[{n}D")
        }
    }

    pub const CLEAR_TO_EOL: &str = "\x1b[K";
    pub const CLEAR_BELOW: &str = "\x1b[J";
    pub const CLEAR_LINE: &str = "\x1b[2K";
    pub const COLUMN_ZERO: &str = "\r";
    pub const CLEAR_SCREEN: &str = "\x1b[2J\x1b[H";

    pub const BRACKETED_PASTE_ON: &str = "\x1b[?2004h";
    pub const BRACKETED_PASTE_OFF: &str = "\x1b[?2004l";
}

pub const SAFE_BOX_DRAWING: &str = "─│┌┐└┘├┤┬┴┼═║╔╗╚╝╠╣┏┓┗┛┣┫┳┻┃━";

pub fn is_putty_safe(text: &str) -> bool {
    text.chars()
        .all(|ch| ch.is_ascii() || SAFE_BOX_DRAWING.contains(ch))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crlf_translates_bare_newlines() {
        assert_eq!(crlf("one\ntwo"), "one\r\ntwo");
        assert_eq!(crlf("a\nb\nc"), "a\r\nb\r\nc");
    }

    #[test]
    fn crlf_does_not_double_an_existing_carriage_return() {
        assert_eq!(crlf("one\r\ntwo"), "one\r\ntwo");
        assert_eq!(crlf("\r\n\r\n"), "\r\n\r\n");
    }

    #[test]
    fn crlf_leaves_text_without_newlines_alone() {
        assert_eq!(crlf("> prompt"), "> prompt");
        assert_eq!(crlf(""), "");
    }

    #[test]
    fn a_lone_carriage_return_survives() {
        assert_eq!(crlf("\rredraw"), "\rredraw");
    }

    #[test]
    fn cursor_moves_of_zero_emit_nothing() {
        assert_eq!(ansi::up(0), "");
        assert_eq!(ansi::down(0), "");
        assert_eq!(ansi::left(0), "");
        assert_eq!(ansi::right(0), "");
    }

    #[test]
    fn cursor_moves_are_the_standard_csi_sequences() {
        assert_eq!(ansi::up(4), "\x1b[4A");
        assert_eq!(ansi::down(2), "\x1b[2B");
        assert_eq!(ansi::right(7), "\x1b[7C");
        assert_eq!(ansi::left(1), "\x1b[1D");
    }

    #[test]
    fn there_is_no_save_restore_cursor_helper() {
        for seq in [
            ansi::CLEAR_TO_EOL,
            ansi::CLEAR_LINE,
            ansi::CLEAR_SCREEN,
            ansi::COLUMN_ZERO,
        ] {
            assert!(!seq.contains("\x1b7"), "{seq:?}");
            assert!(!seq.contains("\x1b8"), "{seq:?}");
            assert!(!seq.contains("\x1b[s"), "{seq:?}");
            assert!(!seq.contains("\x1b[u"), "{seq:?}");
        }
    }

    #[test]
    fn bracketed_paste_has_both_an_on_and_an_off() {
        assert_eq!(ansi::BRACKETED_PASTE_ON, "\x1b[?2004h");
        assert_eq!(ansi::BRACKETED_PASTE_OFF, "\x1b[?2004l");
    }

    #[test]
    fn a_pipe_is_detected_as_not_a_terminal() {
        let mut fds = [0i32; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        assert_eq!(Tty::of_fd(fds[0]), Tty::Piped);
        assert!(!Tty::of_fd(fds[0]).is_interactive());
        unsafe {
            libc::close(fds[0]);
            libc::close(fds[1]);
        }
    }

    #[test]
    fn raw_mode_refuses_a_non_terminal_rather_than_erroring() {
        let mut fds = [0i32; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        assert!(RawMode::enable(fds[0]).is_none());
        unsafe {
            libc::close(fds[0]);
            libc::close(fds[1]);
        }
    }

    #[test]
    fn a_panic_that_skips_every_drop_still_gives_the_terminal_back() {
        let (mut master, mut slave) = (0, 0);
        let rc = unsafe {
            libc::openpty(&raw mut master, &raw mut slave, std::ptr::null_mut(), std::ptr::null(), std::ptr::null())
        };
        assert_eq!(rc, 0, "openpty failed: {}", io::Error::last_os_error());
        let lflag = |fd: RawFd| {
            let mut now: libc::termios = unsafe { std::mem::zeroed() };
            assert_eq!(unsafe { libc::tcgetattr(fd, &raw mut now) }, 0);
            now.c_lflag
        };
        assert_ne!(lflag(slave) & libc::ICANON, 0, "the control failed: a fresh terminal is not line-buffered");
        let raw = RawMode::enable(slave).expect("a pty takes raw mode");
        assert_eq!(lflag(slave) & (libc::ICANON | libc::ECHO), 0, "the control failed: raw mode did not take");
        std::mem::forget(raw);
        let _ = std::panic::catch_unwind(|| panic!("a panic in a release build, where nothing is dropped"));
        let after = lflag(slave);
        unsafe {
            libc::close(master);
            libc::close(slave);
        }
        assert_ne!(
            after & (libc::ICANON | libc::ECHO),
            0,
            "the panic left the terminal raw: no echo and no line editing at the operator's shell"
        );
    }

    #[test]
    fn a_non_terminal_size_falls_back_rather_than_reporting_zero() {
        let mut fds = [0i32; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        assert_eq!(Size::of_fd(fds[0]), FALLBACK_SIZE);
        unsafe {
            libc::close(fds[0]);
            libc::close(fds[1]);
        }
        const { assert!(FALLBACK_SIZE.width > 0 && FALLBACK_SIZE.height > 0) };
    }

    #[test]
    fn the_safe_box_set_is_what_is_declared() {
        for ch in "─│┌┐└┘├┤┬┴┼═║╔╗╚╝╠╣┏┓┗┛┣┫┳┻┃━".chars()
        {
            assert!(SAFE_BOX_DRAWING.contains(ch), "{ch}");
        }
    }

    #[test]
    fn the_banned_characters_are_not_putty_safe() {
        for banned in ["█", "░", "▓", "╱", "╲", "\u{2714}"] {
            assert!(!is_putty_safe(banned), "{banned}");
        }
    }

    #[test]
    fn ascii_chrome_and_safe_box_drawing_both_pass() {
        assert!(is_putty_safe("[####......] 11%"));
        assert!(is_putty_safe("═══════"));
        assert!(is_putty_safe("─────"));
        assert!(is_putty_safe(
            "RESOLUTE  -  0.8.2-RC1  -  BORN IN THE U.S.A"
        ));
    }
}
