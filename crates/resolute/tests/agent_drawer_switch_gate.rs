use std::io::Read;
use std::os::fd::OwnedFd;
use std::process::{Command, Stdio};

mod common;

use common::processes::Owned;
use common::{FakeProvider, Reply};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

struct Fixture {
    root: std::path::PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-drawer-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("project")).unwrap();
        std::fs::create_dir_all(root.join("home")).unwrap();
        Fixture { root }
    }

    fn home(&self) -> std::path::PathBuf {
        self.root.join("home")
    }

    fn project(&self) -> std::path::PathBuf {
        self.root.join("project")
    }

    fn install_agent(&self, name: &str, role: &str) {
        let pkg = self.root.join(format!("pkg-{name}"));
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            pkg.join("resolute.toml"),
            format!(
                "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
                 summary = \"{role}\"\nlicense = \"AGPL-3.0\"\n\n\
                 [identity]\nrole = \"{role}\"\n\
                 persona = \"{name} is careful and brief.\"\n\n\
                 [runtime]\nmodel = \"test/model\"\n\n\
                 [memory]\nscope = \"agent\"\n\n\
                 [schedule]\ntype = \"event-driven\"\n\n\
                 [access]\nprojects = [{project:?}]\n",
                project = self.project().display().to_string()
            ),
        )
        .unwrap();
        assert!(
            self.cli(&["agent", "install", pkg.to_str().unwrap()]),
            "installing `{name}` failed"
        );
        assert!(self.cli(&["agent", "activate", name]), "activating failed");
    }

    fn cli(&self, args: &[&str]) -> bool {
        Command::new(BIN)
            .args(args)
            .current_dir(self.project())
            .env("RESOLUTE_HOME", self.home())
            .env("NO_COLOR", "1")
            .output()
            .expect("the binary did not run")
            .status
            .success()
    }

    fn write_config(&self, text: &str) {
        std::fs::write(self.home().join("config.toml"), text).unwrap();
    }

    fn on_a_terminal(&self, args: &[&str], batches: &[&[u8]]) -> String {
        let (master, slave) = openpty();
        let (out, err, stdin) = (
            slave.try_clone().unwrap(),
            slave.try_clone().unwrap(),
            slave,
        );
        let mut child = Owned::adopt(
            Command::new(BIN)
                .args(args)
                .current_dir(self.project())
                .env("RESOLUTE_HOME", self.home())
                .env("NO_COLOR", "1")
                .env("TERM", "dumb")
                .stdin(Stdio::from(stdin))
                .stdout(Stdio::from(out))
                .stderr(Stdio::from(err))
                .spawn()
                .expect("the binary did not run"),
        );

        {
            use std::io::Write;
            let mut keyboard = std::fs::File::from(master.try_clone().unwrap());
            for batch in batches {
                std::thread::sleep(std::time::Duration::from_millis(2500));
                let _ = keyboard.write_all(batch);
                let _ = keyboard.flush();
            }
            std::thread::sleep(std::time::Duration::from_millis(2500));
            let _ = keyboard.write_all(b"/end\r");
            let _ = keyboard.flush();
        }

        let mut file = std::fs::File::from(master);
        let reader = std::thread::spawn(move || {
            let mut screen = Vec::new();
            let _ = file.read_to_end(&mut screen);
            screen
        });

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(25);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if std::time::Instant::now() >= deadline => {
                    let _ = child.kill();
                    break;
                }
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(100)),
                Err(err) => panic!("could not wait for the binary: {err}"),
            }
        }
        let _ = child.wait();
        common::stop_fixture_daemon(&self.home());
        String::from_utf8_lossy(&reader.join().expect("the pty reader panicked")).into_owned()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        common::stop_fixture_daemon(&self.home());
        if std::env::var_os("RESOLUTE_KEEP_FIXTURE").is_none() {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

fn openpty() -> (OwnedFd, OwnedFd) {
    use std::os::fd::FromRawFd;
    let (mut master, mut slave) = (0, 0);
    // SAFETY: two valid out pointers, and the remaining three arguments are
    // null, which `openpty` documents as "use the defaults".
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    assert_eq!(rc, 0, "openpty failed");
    // SAFETY: both descriptors were just created by `openpty` and are owned here.
    unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) }
}

const TO_THE_NEXT_AGENT: &[u8] = b"\x1bm\x1b[C\x1b[C\x1b[B\r";

fn config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

#[test]
fn gate_selecting_another_agent_opens_that_agents_session() {
    let fixture = Fixture::new("switch");
    fixture.install_agent("scout", "Research specialist");
    fixture.install_agent("writer", "Drafts copy");
    let provider = FakeProvider::start(vec![Reply::text("Understood.")]);
    fixture.write_config(&config(&provider));

    let screen = fixture.on_a_terminal(
        &["run", "--no-setup", "--agent", "scout"],
        &[TO_THE_NEXT_AGENT],
    );

    assert!(
        screen.contains("Running as agent `writer`"),
        "selecting `writer` in the Agent drawer did not open its session:\n{screen}"
    );
    assert!(
        screen.contains("Running as agent `scout`"),
        "the first agent never ran, so this proves nothing about switching:\n{screen}"
    );
}

#[test]
fn control_pressing_enter_on_the_current_agent_switches_nothing() {
    let fixture = Fixture::new("noop");
    fixture.install_agent("scout", "Research specialist");
    fixture.install_agent("writer", "Drafts copy");
    let provider = FakeProvider::start(vec![Reply::text("Understood.")]);
    fixture.write_config(&config(&provider));

    let screen = fixture.on_a_terminal(
        &["run", "--no-setup", "--agent", "scout"],
        &[b"\x1bm\x1b[C\x1b[C\r".as_slice()],
    );

    assert!(
        !screen.contains("Running as agent `writer`"),
        "Enter on the agent already running switched to another one:\n{screen}"
    );
    assert!(
        screen.contains("Running as agent `scout`"),
        "no session ran, so the check above proves nothing:\n{screen}"
    );
}

const BACK_AGAIN: &[u8] = b"\x1bm\x1b[C\x1b[C\x1b[A\r";

#[test]
fn gate_switching_back_resumes_the_first_session_rather_than_starting_a_second() {
    let fixture = Fixture::new("resume");
    fixture.install_agent("scout", "Research specialist");
    fixture.install_agent("writer", "Drafts copy");
    let provider = FakeProvider::start(vec![Reply::text("Understood.")]);
    fixture.write_config(&config(&provider));

    let screen = fixture.on_a_terminal(
        &["run", "--no-setup", "--agent", "scout"],
        &[TO_THE_NEXT_AGENT, BACK_AGAIN],
    );

    assert!(
        screen.contains("Running as agent `writer`"),
        "the first switch did not happen:\n{screen}"
    );
    let sessions = common::reads::absent_or_list(&fixture.home().join("sessions")).len();
    let starts = screen.matches("Running as agent").count();
    assert!(
        starts >= 3,
        "expected three session starts (scout, writer, scout again) and saw \
         {starts}: the second switch never happened, so the session count below \
         would prove nothing.\n{screen}"
    );
    assert_eq!(
        sessions, 2,
        "expected one session per agent and found {sessions}: switching back \
         started a second session for the same agent instead of resuming its \
         open one.\n{screen}"
    );
}

#[test]
fn gate_slash_agent_switches_the_same_way_the_drawer_does() {
    let fixture = Fixture::new("slash");
    fixture.install_agent("scout", "Research specialist");
    fixture.install_agent("writer", "Drafts copy");
    let provider = FakeProvider::start(vec![Reply::text("Understood.")]);
    fixture.write_config(&config(&provider));

    let screen = fixture.on_a_terminal(
        &["run", "--no-setup", "--agent", "scout"],
        &[b"/agent writer\r".as_slice()],
    );

    assert!(
        screen.contains("Running as agent `writer`"),
        "`/agent writer` did not open that agent's session:\n{screen}"
    );
    assert!(
        screen.contains("Running as agent `scout`"),
        "the first agent never ran, so this proves nothing about switching:\n{screen}"
    );
}

#[test]
fn control_slash_agent_naming_the_running_agent_switches_nothing() {
    let fixture = Fixture::new("slashnoop");
    fixture.install_agent("scout", "Research specialist");
    fixture.install_agent("writer", "Drafts copy");
    let provider = FakeProvider::start(vec![Reply::text("Understood.")]);
    fixture.write_config(&config(&provider));

    let screen = fixture.on_a_terminal(
        &["run", "--no-setup", "--agent", "scout"],
        &[b"/agent scout\r".as_slice()],
    );

    assert!(
        screen.contains("already serving"),
        "`/agent scout` in scout's own session said nothing about it:\n{screen}"
    );
    assert_eq!(
        screen.matches("Running as agent").count(),
        1,
        "naming the agent already serving started another session:\n{screen}"
    );
}

#[test]
fn no_color_at_a_terminal_drops_the_colors_and_keeps_the_screen_control() {
    let fixture = Fixture::new("no-color-terminal");
    let provider = FakeProvider::start(vec![Reply::text("Understood.")]);
    fixture.write_config(&config(&provider));

    let screen = fixture.on_a_terminal(&["run", "--no-setup"], &[]);

    assert!(
        screen.contains("Mode none"),
        "the control failed: the session was never drawn at the terminal:\n{screen}"
    );
    assert!(
        screen.contains("\x1b[?2004h"),
        "NO_COLOR at a terminal stripped the screen control along with the colors, so \
         the session cannot be drawn in place:\n{screen:?}"
    );
    assert!(
        !screen.contains("\x1b[38;") && !screen.contains("\x1b[48;"),
        "NO_COLOR at a terminal still drew colors:\n{screen:?}"
    );
}
