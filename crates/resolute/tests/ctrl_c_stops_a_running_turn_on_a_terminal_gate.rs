use std::io::Read;
use std::os::fd::OwnedFd;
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

#[test]
fn ctrl_c_typed_while_the_model_is_answering_stops_the_turn_and_says_so() {
    let provider = FakeProvider::start_concurrent(vec![Reply::text("Too late.")], Duration::from_secs(20));
    let root = resolute::storage::scratch::root().join(format!("resolute-ctrl-c-{}", std::process::id()));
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
    let (out, err, stdin) = (slave.try_clone().unwrap(), slave.try_clone().unwrap(), slave);
    let mut command = Command::new(BIN);
    command
        .args(["run", "--no-setup", "say something"])
        .current_dir(root.join("project"))
        .env("RESOLUTE_HOME", root.join("home"))
        .env("NO_COLOR", "1")
        .env("TERM", "dumb")
        .stdin(Stdio::from(stdin))
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err));
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid and the TIOCSCTTY ioctl are async-signal-safe, and only make
        // the pty on stdin this child's controlling terminal, as a terminal emulator does.
        unsafe {
            command.pre_exec(|| {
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
    let pressed = Instant::now();
    {
        use std::io::Write;
        let mut keyboard = std::fs::File::from(master);
        let _ = keyboard.write_all(b"\x03");
        let _ = keyboard.flush();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let layout = resolute::storage::Layout::at(root.join("home"));
            let rows = resolute::cli::sessions_cmd::scan(&layout);
            let id = rows.last().expect("the starting session was not registered").id.clone();
            let client = resolute::cli::client::Client::connect(&root.join("home/resolute.sock")).unwrap();
            let status = client.request(&resolute::daemon::protocol::ClientMessage::Status {session_id:id}, |frame| match frame {
                resolute::daemon::protocol::ServerMessage::Reply {data} => Some(Ok(data.clone())), _ => None,
            }).unwrap();
            if status["input_waiting"] == true && status["state"] == "waiting_user_input" {
                assert_eq!(status["worker_running"], true);
                assert!(status["clients"].as_u64().unwrap() > 0);
                break;
            }
            assert!(Instant::now() < deadline, "the first interrupt did not stop the turn: {status}");
            std::thread::sleep(Duration::from_millis(25));
        }
        keyboard.write_all(b"\x03").unwrap();
        keyboard.flush().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = child.kill();
    }
    let stopped_after = pressed.elapsed();
    let _ = child.wait();
    common::stop_fixture_daemon(&root.join("home"));
    let screen = String::from_utf8_lossy(&reader.join().expect("the pty reader panicked")).into_owned();
    let _ = std::fs::remove_dir_all(&root);

    assert!(reached_the_model, "the control: the turn never reached the model, so there was nothing to stop:\n{screen}");
    assert!(
        stopped_after < Duration::from_secs(10),
        "Ctrl-C typed during the turn stopped nothing: the session ran on for {stopped_after:?}, until the held reply\n{screen}"
    );
    assert!(screen.contains("turn did not finish"), "the session ended without saying it was interrupted:\n{screen}");
    assert!(!screen.contains("Too late."), "the reply the operator stopped was drawn anyway:\n{screen}");
}
