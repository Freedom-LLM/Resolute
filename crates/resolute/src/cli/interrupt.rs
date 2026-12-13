use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);
static PRESSED: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

fn say_it_was_pressed() {
    let fd = PRESSED.load(Ordering::SeqCst);
    if fd >= 0 {
        // SAFETY: write is async-signal-safe; the descriptor is this process's own nonblocking pipe end,
        // and a full pipe or a closed end only makes the call fail.
        unsafe {
            libc::write(fd, b"!".as_ptr().cast(), 1);
        }
    }
}

extern "C" fn on_interrupt(_: libc::c_int) {
    INTERRUPTED.store(true, Ordering::SeqCst);
    say_it_was_pressed();
    // SAFETY: sigemptyset and sigaction are async-signal-safe, and the action is a zeroed local
    // whose handler restores the terminal before the default action ends the process.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = crate::cli::ui::term::give_the_terminal_back_then_end as extern "C" fn(libc::c_int) as usize;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut());
    }
}

pub struct CtrlC {
    watching: Arc<AtomicBool>,
    watcher: Option<std::thread::JoinHandle<()>>,
    before: Option<libc::sigaction>,
    pressed: Option<(std::os::fd::OwnedFd, std::os::fd::OwnedFd)>,
}

pub fn stops_the_turn(flag: Arc<AtomicBool>) -> CtrlC {
    INTERRUPTED.store(false, Ordering::SeqCst);
    let pressed = a_pipe();
    if let Some((_, write)) = pressed.as_ref() {
        PRESSED.store(std::os::fd::AsRawFd::as_raw_fd(write), Ordering::SeqCst);
    }
    // SAFETY: reading the current SIGINT disposition into a zeroed sigaction this call owns.
    let before = unsafe {
        let mut before: libc::sigaction = std::mem::zeroed();
        libc::sigaction(libc::SIGINT, std::ptr::null(), &mut before);
        before
    };
    let ignored = before.sa_sigaction == libc::SIG_IGN;
    if !ignored {
        // SAFETY: a zeroed sigaction with a handler that stores to an atomic and re-arms SIGINT,
        // both async-signal-safe; the second Ctrl-C gives the terminal back and ends the process.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_interrupt as extern "C" fn(libc::c_int) as usize;
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut());
        }
    }
    let watching = Arc::new(AtomicBool::new(true));
    let still = Arc::clone(&watching);
    let watcher = std::thread::spawn(move || {
        while still.load(Ordering::SeqCst) {
            if INTERRUPTED.load(Ordering::SeqCst) {
                flag.store(true, Ordering::SeqCst);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    });
    CtrlC { watching, watcher: Some(watcher), before: (!ignored).then_some(before), pressed }
}

fn a_pipe() -> Option<(std::os::fd::OwnedFd, std::os::fd::OwnedFd)> {
    use std::os::fd::FromRawFd;
    let mut ends = [0 as libc::c_int; 2];
    // SAFETY: pipe2 fills the two descriptors of this local array, which are owned below only on success.
    if unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
        return None;
    }
    // SAFETY: pipe2 succeeded, so both descriptors are new and owned by nothing else.
    Some(unsafe { (std::os::fd::OwnedFd::from_raw_fd(ends[0]), std::os::fd::OwnedFd::from_raw_fd(ends[1])) })
}

pub fn pressed_at_a_question() {
    INTERRUPTED.store(true, Ordering::SeqCst);
    say_it_was_pressed();
}

impl CtrlC {
    pub fn wakes(&self) -> Option<std::os::fd::BorrowedFd<'_>> {
        use std::os::fd::AsFd;
        self.pressed.as_ref().map(|(read, _)| read.as_fd())
    }
}

impl Drop for CtrlC {
    fn drop(&mut self) {
        if let Some((_, write)) = self.pressed.as_ref() {
            let _ = PRESSED.compare_exchange(std::os::fd::AsRawFd::as_raw_fd(write), -1, Ordering::SeqCst, Ordering::SeqCst);
        }
        self.watching.store(false, Ordering::SeqCst);
        if let Some(watcher) = self.watcher.take() {
            let _ = watcher.join();
        }
        if let Some(before) = self.before.take() {
            // SAFETY: putting back the SIGINT disposition read before the handler went in.
            unsafe {
                libc::sigaction(libc::SIGINT, &before, std::ptr::null_mut());
            }
        }
    }
}
