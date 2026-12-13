mod common;

use common::processes::Owned;
use common::{BIN, FakeProvider, Fixture, Reply};
use std::io::Read;
use std::os::fd::{FromRawFd, OwnedFd};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const WATCH: Duration = Duration::from_secs(6);

const NOTICE: &str = "Read-only";

const READY: &str = "Agent";

fn wait_until(mut done: impl FnMut() -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(45);
    while Instant::now() < deadline {
        if done() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for {what}");
}

struct Client {
    child: Owned,
    keyboard: std::fs::File,
    screen: Arc<Mutex<Vec<u8>>>,
    reader: Option<std::thread::JoinHandle<()>>,
}

impl Client {
    fn attach(fixture: &Fixture, session: &str) -> Client {
        let (master, slave) = openpty();
        let (out, err, stdin) = (
            slave.try_clone().expect("dup the pty"),
            slave.try_clone().expect("dup the pty"),
            slave,
        );
        let child = Owned::adopt(
            Command::new(BIN)
                .args(["attach", session])
                .current_dir(fixture.project())
                .env("RESOLUTE_HOME", fixture.home())
                .env("NO_COLOR", "1")
                .env("TERM", "xterm-256color")
                .stdin(Stdio::from(stdin))
                .stdout(Stdio::from(out))
                .stderr(Stdio::from(err))
                .spawn()
                .expect("the client did not start"),
        );

        let keyboard = std::fs::File::from(master.try_clone().expect("dup the pty master"));
        let screen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&screen);
        let mut file = std::fs::File::from(master);
        let reader = std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(read) = file.read(&mut buf) {
                if read == 0 {
                    break;
                }
                sink.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .extend_from_slice(&buf[..read]);
            }
        });
        Client {
            child,
            keyboard,
            screen,
            reader: Some(reader),
        }
    }

    fn type_line(&mut self, line: &str) {
        use std::io::Write as _;
        let _ = self.keyboard.write_all(format!("{line}\r").as_bytes());
        let _ = self.keyboard.flush();
    }

    fn wait_until_drawn(&self, marker: &str) {
        let deadline = Instant::now() + Duration::from_secs(45);
        while Instant::now() < deadline {
            if self.drawn().contains(marker) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("the client never drew `{marker}`: {}", self.drawn());
    }

    fn drawn(&self) -> String {
        let bytes = self
            .screen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn stop(mut self) -> String {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        self.drawn()
    }
}

fn openpty() -> (OwnedFd, OwnedFd) {
    let mut master = -1;
    let mut slave = -1;
    // SAFETY: both out-parameters are owned locals and the three optional
    // arguments are null, which `openpty` documents as "use the defaults".
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    assert_eq!(rc, 0, "openpty failed: {}", std::io::Error::last_os_error());
    // SAFETY: `openpty` returned success, so both descriptors are open and owned
    // by this process; nothing else holds them.
    unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) }
}

fn daemon_with_session(fixture: &Fixture) -> (Owned, FakeProvider, String) {
    let provider = FakeProvider::start(vec![Reply::text("A quiet answer.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-readonly-0001\"\n",
        provider.base_url()
    ));
    let daemon = Owned::adopt(
        Command::new(BIN)
            .args(["daemon", "start"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the daemon did not start"),
    );
    let socket = fixture.home().join("resolute.sock");
    wait_until(|| socket.exists(), "the daemon socket");

    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| {
            panic!(
                "run --detach named no session: {}{}",
                run.stdout, run.stderr
            )
        })
        .to_string();
    (daemon, provider, session)
}

fn user_messages(fixture: &Fixture, session: &str) -> usize {
    let path = fixture
        .home()
        .join("sessions")
        .join(session)
        .join("events.jsonl");
    common::reads::absent_or_read(&path)
        .lines()
        .filter(|line| line.contains("\"user_msg\""))
        .count()
}

#[test]
fn the_second_client_is_told_it_is_read_only_and_the_first_is_not() {
    let fixture = Fixture::new("read-only-told");
    let (_daemon, _provider, session) = daemon_with_session(&fixture);

    let first = Client::attach(&fixture, &session);
    first.wait_until_drawn(READY);
    let second = Client::attach(&fixture, &session);
    std::thread::sleep(WATCH);

    let second_screen = second.stop();
    let first_screen = first.stop();

    assert!(
        second_screen.contains(NOTICE),
        "the read-only client was not told: {second_screen}"
    );
    assert!(
        !first_screen.contains(NOTICE),
        "the interactive client was told it is read-only: {first_screen}"
    );
}

#[test]
fn the_notice_matches_what_the_daemon_actually_enforces() {
    let fixture = Fixture::new("read-only-enforced");
    let (_daemon, _provider, session) = daemon_with_session(&fixture);

    let mut first = Client::attach(&fixture, &session);
    first.wait_until_drawn(READY);
    std::thread::sleep(Duration::from_secs(1));
    first.type_line("a line from the interactive client");
    std::thread::sleep(WATCH);
    let interactive_arrived = user_messages(&fixture, &session);
    assert_eq!(
        interactive_arrived, 1,
        "the interactive client's typing never reached the session, so this \
         gate cannot tell enforcement from a broken input path"
    );

    let mut second = Client::attach(&fixture, &session);
    second.wait_until_drawn(READY);
    std::thread::sleep(Duration::from_secs(1));
    second.type_line("a line from the read-only client");
    std::thread::sleep(WATCH);
    let after = user_messages(&fixture, &session);

    let second_screen = second.stop();
    let _ = first.stop();

    assert_eq!(
        after, interactive_arrived,
        "the read-only client's typing reached the session, so the notice it \
         was shown is false"
    );
    assert!(
        second_screen.contains(NOTICE),
        "the client whose typing was discarded was not told why: {second_screen}"
    );
}
