use std::io::Read;
use std::os::fd::{AsRawFd, OwnedFd};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

mod common;

use common::processes::Owned;
use common::{FakeProvider, Reply};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

fn openpty() -> (OwnedFd, OwnedFd) {
    use std::os::fd::FromRawFd;
    let (mut master, mut slave) = (0, 0);
    // SAFETY: two valid out pointers, and the remaining three arguments are
    // null, which `openpty` documents as "use the defaults".
    let rc = unsafe {
        libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), std::ptr::null())
    };
    assert_eq!(rc, 0, "openpty failed");
    // SAFETY: both descriptors were just created by `openpty` and are owned here.
    unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) }
}

fn line_discipline(fd: &OwnedFd) -> libc::tcflag_t {
    // SAFETY: a zeroed termios this call owns, filled by tcgetattr on a live terminal descriptor.
    unsafe {
        let mut now: libc::termios = std::mem::zeroed();
        assert_eq!(libc::tcgetattr(fd.as_raw_fd(), &mut now), 0, "the terminal settings could not be read");
        now.c_lflag
    }
}

struct Left {
    reached_the_model: bool,
    during_the_turn: libc::tcflag_t,
    after_the_end: libc::tcflag_t,
    ended: bool,
    screen: String,
}

fn signaled_during_a_turn(tag: &str, signals: &[libc::c_int], quit_ignored: bool) -> Left {
    let provider = FakeProvider::start_concurrent(vec![Reply::text("Too late.")], Duration::from_secs(20));
    let root = resolute::storage::scratch::root().join(format!("resolute-signal-ends-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("project")).unwrap();
    std::fs::create_dir_all(root.join("home")).unwrap();
    let _root = common::processes::FixtureRoot(root.clone());
    std::fs::write(
        root.join("home").join("config.toml"),
        format!(
            "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
            provider.base_url()
        ),
    )
    .unwrap();

    let (master, slave) = openpty();
    let held = slave.try_clone().unwrap();
    let (out, err, stdin) = (slave.try_clone().unwrap(), slave.try_clone().unwrap(), slave);
    let mut command = Command::new(BIN);
    command
        .args(["run", "--no-setup", "say something"])
        .current_dir(root.join("project"))
        .env("RESOLUTE_HOME", root.join("home"))
        .env("NO_COLOR", "1")
        .env("TERM", "xterm-256color")
        .stdin(Stdio::from(stdin))
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err));
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: signal, setsid and the TIOCSCTTY ioctl are async-signal-safe; they keep the
        // disposition a shell would hand a background job and make the pty this child's
        // controlling terminal, as a terminal emulator does.
        unsafe {
            command.pre_exec(move || {
                if quit_ignored {
                    libc::signal(libc::SIGQUIT, libc::SIG_IGN);
                }
                libc::setsid();
                libc::ioctl(0, libc::TIOCSCTTY, 0);
                Ok(())
            });
        }
    }
    let mut child = Owned::adopt(command.spawn().expect("the binary did not run"));
    drop(command);

    let mut file = std::fs::File::from(master.try_clone().unwrap());
    let reader = std::thread::spawn(move || {
        let mut screen = Vec::new();
        let _ = file.read_to_end(&mut screen);
        screen
    });

    let asked = Instant::now() + Duration::from_secs(10);
    while provider.requests().is_empty() && Instant::now() < asked {
        std::thread::sleep(Duration::from_millis(50));
    }
    let reached_the_model = !provider.requests().is_empty();
    std::thread::sleep(Duration::from_millis(500));
    let during_the_turn = line_discipline(&held);
    let keyboard = std::fs::File::from(master);
    for signal in signals {
        // SAFETY: kill sends a signal to the child this test started and still holds.
        unsafe { libc::kill(child.pid() as libc::pid_t, *signal) };
        std::thread::sleep(Duration::from_millis(400));
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let ended = !matches!(child.try_wait(), Ok(None));
    let after_the_end = line_discipline(&held);
    let _ = child.kill();
    let _ = child.wait();
    drop(keyboard);
    drop(held);
    common::stop_fixture_daemon(&root.join("home"));
    let screen = String::from_utf8_lossy(&reader.join().expect("the pty reader panicked")).into_owned();
    let _ = std::fs::remove_dir_all(&root);
    Left { reached_the_model, during_the_turn, after_the_end, ended, screen }
}

fn gives_the_terminal_back(tag: &str, signals: &[libc::c_int], what: &str) {
    let left = signaled_during_a_turn(tag, signals, false);
    assert!(left.reached_the_model, "the control failed: the turn never reached the model:\n{}", left.screen);
    assert_eq!(
        left.during_the_turn & (libc::ICANON | libc::ECHO),
        0,
        "the control failed: the terminal was not in raw mode during the turn, so nothing was left to give back:\n{}",
        left.screen
    );
    assert!(left.ended, "the control failed: {what} during a turn did not end the command:\n{}", left.screen);
    assert_eq!(
        left.after_the_end & (libc::ICANON | libc::ECHO),
        libc::ICANON | libc::ECHO,
        "{what} during a turn ended the command with the terminal still in raw mode, so the shell gets no echo and no line editing:\n{}",
        left.screen
    );
}

#[test]
fn a_second_interrupt_during_a_turn_ends_the_command_with_the_terminal_given_back() {
    gives_the_terminal_back("twice", &[libc::SIGINT, libc::SIGINT], "A second SIGINT");
}

#[test]
fn a_quit_signal_during_a_turn_ends_the_command_with_the_terminal_given_back() {
    gives_the_terminal_back("quit", &[libc::SIGQUIT], "SIGQUIT");
}

#[test]
fn a_quit_signal_the_shell_started_the_command_ignoring_stays_ignored_during_a_turn() {
    let control = signaled_during_a_turn("quit-control", &[libc::SIGQUIT], false);
    let ignored = signaled_during_a_turn("quit-ignored", &[libc::SIGQUIT], true);
    assert!(control.reached_the_model && ignored.reached_the_model, "the control failed: a turn never reached the model:\n{}", ignored.screen);
    assert!(control.ended, "the control failed: SIGQUIT at its default did not end the command, so the row below measures nothing:\n{}", control.screen);
    assert!(
        !ignored.ended,
        "a command its shell started with SIGQUIT ignored, as a background job is, was ended by a SIGQUIT meant for the job in front:\n{}",
        ignored.screen
    );
}
