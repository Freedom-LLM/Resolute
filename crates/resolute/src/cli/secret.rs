static BEFORE_THE_SECRET_PROMPT: std::sync::OnceLock<libc::termios> = std::sync::OnceLock::new();
static THE_SECRET_PROMPTS_FD: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(libc::STDIN_FILENO);

extern "C" fn echo_back_then_interrupt(signal: libc::c_int) {
    if let Some(saved) = BEFORE_THE_SECRET_PROMPT.get() {
        unsafe { libc::tcsetattr(THE_SECRET_PROMPTS_FD.load(std::sync::atomic::Ordering::Relaxed), libc::TCSANOW, saved) };
    }
    unsafe {
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
}

pub fn read_hidden_line(prompt: &str) -> std::io::Result<Option<String>> {
    use std::io::{BufRead, Write};

    let fd = libc::STDIN_FILENO;
    let tty = unsafe { libc::isatty(fd) } == 1;
    let mut saved: libc::termios = unsafe { std::mem::zeroed() };
    let mut interrupted: libc::sigaction = unsafe { std::mem::zeroed() };
    let mut answers_signals = false;
    let hidden = tty && unsafe { libc::tcgetattr(fd, &raw mut saved) } == 0 && {
        let _ = BEFORE_THE_SECRET_PROMPT.set(saved);
        answers_signals = true;
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = echo_back_then_interrupt as extern "C" fn(libc::c_int) as usize;
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(libc::SIGINT, &action, &raw mut interrupted);
            libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut());
            libc::sigaction(libc::SIGHUP, &action, std::ptr::null_mut());
        }
        let mut quiet = saved;
        quiet.c_lflag &= !libc::ECHO;
        unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &raw const quiet) == 0 }
    };
    if tty && !hidden {
        println!("(The value will be visible as you type.)");
    }
    print!("{prompt}: ");
    std::io::stdout().flush()?;

    let mut line = String::new();
    let read = std::io::stdin().lock().read_line(&mut line);
    if hidden {
        unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &raw const saved) };
        println!();
    }
    if answers_signals {
        unsafe {
            let mut default: libc::sigaction = std::mem::zeroed();
            default.sa_sigaction = libc::SIG_DFL;
            libc::sigaction(libc::SIGINT, &interrupted, std::ptr::null_mut());
            libc::sigaction(libc::SIGTERM, &default, std::ptr::null_mut());
            libc::sigaction(libc::SIGHUP, &default, std::ptr::null_mut());
        }
    }
    match read {
        Ok(0) => Ok(None),
        Ok(_) => Ok(Some(line)),
        Err(err) => Err(err),
    }
}

pub(crate) fn in_the_foreground_of(terminal: std::os::fd::RawFd) -> bool {
    unsafe { libc::tcgetpgrp(terminal) == libc::getpgrp() }
}

pub fn read_hidden_line_from_the_terminal(prompt: &str) -> Result<String, String> {
    use std::io::{BufRead, Write};
    use std::os::fd::AsRawFd;

    let mut terminal = std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty").map_err(|err| {
        format!("There is no terminal to ask for the password on ({err}). This act asks for the user password on the operator's own terminal and never reads it from a pipe or a file. The operator runs it from their own shell, in a terminal.")
    })?;
    let fd = terminal.as_raw_fd();
    if !in_the_foreground_of(fd) {
        return Err("This act asks for the user password only from the process in the foreground of the terminal, and this one is not in the foreground. Nothing was asked and nothing was changed. The operator runs it from their own shell, in the foreground.".to_string());
    }
    let mut saved: libc::termios = unsafe { std::mem::zeroed() };
    if unsafe { libc::tcgetattr(fd, &raw mut saved) } != 0 {
        return Err("The terminal could not be set to hide what is typed, so no password was asked for. The operator runs this from a terminal that hides typing.".to_string());
    }
    let _ = BEFORE_THE_SECRET_PROMPT.set(saved);
    THE_SECRET_PROMPTS_FD.store(fd, std::sync::atomic::Ordering::Relaxed);
    let mut interrupted: libc::sigaction = unsafe { std::mem::zeroed() };
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = echo_back_then_interrupt as extern "C" fn(libc::c_int) as usize;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(libc::SIGINT, &action, &raw mut interrupted);
        libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut());
        libc::sigaction(libc::SIGHUP, &action, std::ptr::null_mut());
    }
    let mut quiet = saved;
    quiet.c_lflag &= !libc::ECHO;
    let hidden = unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &raw const quiet) } == 0;
    let mut line = String::new();
    let read = match hidden {
        true => write!(terminal, "{prompt}: ").and_then(|()| terminal.flush()).and_then(|()| std::io::BufReader::new(&terminal).read_line(&mut line)),
        false => Ok(0),
    };
    unsafe {
        libc::tcsetattr(fd, libc::TCSAFLUSH, &raw const saved);
        let mut default: libc::sigaction = std::mem::zeroed();
        default.sa_sigaction = libc::SIG_DFL;
        libc::sigaction(libc::SIGINT, &interrupted, std::ptr::null_mut());
        libc::sigaction(libc::SIGTERM, &default, std::ptr::null_mut());
        libc::sigaction(libc::SIGHUP, &default, std::ptr::null_mut());
    }
    THE_SECRET_PROMPTS_FD.store(libc::STDIN_FILENO, std::sync::atomic::Ordering::Relaxed);
    let _ = writeln!(terminal);
    match (hidden, read) {
        (false, _) => Err("The terminal would not hide what is typed, so no password was asked for. The operator runs this from a terminal that hides typing.".to_string()),
        (true, Ok(0)) => Err("No password was entered, so nothing was changed. The operator runs it again and types the user password.".to_string()),
        (true, Ok(_)) => Ok(line.trim_end_matches(['\n', '\r']).to_string()),
        (true, Err(err)) => Err(format!("The password could not be read ({err}), so nothing was changed. The operator runs it again from their own terminal and types the user password.")),
    }
}

#[cfg(test)]
mod tests {
    use std::os::fd::AsRawFd;

    #[test]
    fn a_process_that_is_not_the_foreground_of_a_terminal_is_refused_before_anything_is_asked() {
        let (mut master, mut slave) = (0, 0);
        let opened = unsafe { libc::openpty(&raw mut master, &raw mut slave, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) };
        assert_eq!(opened, 0, "the control failed: this host gave no pty, so the foreground check is not measured");
        let master = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(master) };
        let slave = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(slave) };
        let on_a_terminal_that_is_not_ours = super::in_the_foreground_of(slave.as_raw_fd());
        let not_a_terminal = super::in_the_foreground_of(std::fs::File::open("/dev/null").unwrap().as_raw_fd());
        drop(master);
        assert!(!on_a_terminal_that_is_not_ours, "a process that is not the foreground group of the terminal it opened was taken for the operator's shell");
        assert!(!not_a_terminal, "a descriptor that is no terminal was taken for the foreground of one");
    }

    const BACKGROUND_REFUSED: i32 = 1;
    const FOREGROUND_TAKEN: i32 = 2;
    const NO_SESSION: i32 = 64;
    const NO_CONTROLLING_TERMINAL: i32 = 65;
    const NO_SECOND_GROUP: i32 = 66;
    const NO_GROUP_OF_ITS_OWN: i32 = 67;
    const STILL_IN_THE_FOREGROUND: i32 = 68;
    const FOREGROUND_NOT_TAKEN: i32 = 69;
    const THE_PROMPT_ASKED_IN_THE_BACKGROUND: i32 = 70;

    fn exit_status_of(child: libc::pid_t) -> i32 {
        let mut status = 0;
        while unsafe { libc::waitpid(child, &raw mut status, 0) } < 0 {
            if std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
                return -1;
            }
        }
        if libc::WIFEXITED(status) { libc::WEXITSTATUS(status) } else { -1 }
    }

    #[test]
    fn a_member_of_the_terminals_session_in_a_background_group_is_refused_and_the_foreground_group_is_not() {
        let (mut master, mut slave) = (0, 0);
        let opened = unsafe { libc::openpty(&raw mut master, &raw mut slave, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) };
        assert_eq!(opened, 0, "the control failed: this host gave no pty, so the foreground check is not measured");
        let leader = unsafe { libc::fork() };
        assert!(leader >= 0, "the control failed: no process could be started to hold the terminal");
        if leader == 0 {
            unsafe {
                libc::close(master);
                if libc::setsid() < 0 {
                    libc::_exit(NO_SESSION);
                }
                if libc::ioctl(slave, libc::TIOCSCTTY, 0) != 0 {
                    libc::_exit(NO_CONTROLLING_TERMINAL);
                }
                let member = libc::fork();
                if member < 0 {
                    libc::_exit(NO_SECOND_GROUP);
                }
                if member == 0 {
                    if libc::setpgid(0, 0) != 0 {
                        libc::_exit(NO_GROUP_OF_ITS_OWN);
                    }
                    if super::in_the_foreground_of(slave) {
                        libc::_exit(STILL_IN_THE_FOREGROUND);
                    }
                    libc::signal(libc::SIGTTIN, libc::SIG_IGN);
                    libc::signal(libc::SIGTTOU, libc::SIG_IGN);
                    libc::alarm(20);
                    match super::read_hidden_line_from_the_terminal("User password") {
                        Err(why) if why.contains("not in the foreground") => {}
                        _ => libc::_exit(THE_PROMPT_ASKED_IN_THE_BACKGROUND),
                    }
                    libc::signal(libc::SIGTTOU, libc::SIG_IGN);
                    if libc::tcsetpgrp(slave, libc::getpgrp()) != 0 || !super::in_the_foreground_of(slave) {
                        libc::_exit(FOREGROUND_NOT_TAKEN);
                    }
                    libc::_exit(BACKGROUND_REFUSED | FOREGROUND_TAKEN);
                }
                libc::_exit(exit_status_of(member));
            }
        }
        unsafe { libc::close(slave) };
        let said = exit_status_of(leader);
        unsafe { libc::close(master) };
        assert!(![NO_SESSION, NO_CONTROLLING_TERMINAL, NO_SECOND_GROUP, NO_GROUP_OF_ITS_OWN].contains(&said), "the control failed: the pty could not be made a session's terminal with a second group in it (step {said}), so the background check is not measured");
        assert_ne!(said, THE_PROMPT_ASKED_IN_THE_BACKGROUND, "the password prompt went ahead for a process in a background group of the terminal's session, so a tool's process group can raise it");
        assert_ne!(said, STILL_IN_THE_FOREGROUND, "a member of the terminal's session in a background group was taken for the foreground, so a tool's process group passes the check");
        assert_eq!(said, BACKGROUND_REFUSED | FOREGROUND_TAKEN, "the group made the terminal's foreground was not taken for it, so the check refuses the operator's own shell too (step {said})");
    }
}
