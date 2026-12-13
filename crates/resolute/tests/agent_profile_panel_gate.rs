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
            "resolute-profile-{tag}-{}-{:?}",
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

    fn install_agent(&self, name: &str, role: &str, persona: &str) {
        let pkg = self.root.join(format!("pkg-{name}"));
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            pkg.join("resolute.toml"),
            format!(
                "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
                 summary = \"{role}\"\nlicense = \"AGPL-3.0\"\n\n\
                 [identity]\nrole = \"{role}\"\n\
                 persona = \"{persona}\"\n\n\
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
            std::thread::sleep(std::time::Duration::from_millis(2000));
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

fn config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

const OPEN_THE_MODE_DRAWER: &[u8] = b"\x1bm";

const OPEN_THE_AGENT_DRAWER: &[u8] = b"\x1bm\x1b[C\x1b[C";

const AGENT_DRAWER_ON_THE_NEXT_AGENT: &[u8] = b"\x1bm\x1b[C\x1b[C\x1b[B";

#[test]
fn control_the_mode_dropdown_reaches_the_screen() {
    let fixture = Fixture::new("mode");
    let provider = FakeProvider::start(vec![Reply::text("Understood.")]);
    fixture.write_config(&config(&provider));

    let screen = fixture.on_a_terminal(&["run", "--no-setup"], &[OPEN_THE_MODE_DRAWER]);

    assert!(
        screen.contains("[ ]") || screen.contains("[x]"),
        "Alt+M opened the Mode drawer and no dropdown was drawn: the \
         checkboxes are what make a multi-select legible, and without them the \
         operator toggles modes blind.\n{screen}"
    );
    let lower = screen.to_lowercase();
    assert!(
        lower.contains(">[x] deep-reasoning") || lower.contains(">[ ] deep-reasoning"),
        "the Mode dropdown drew no cursor-marked checkbox row for an installed \
         mode:\n{screen}"
    );
}

#[test]
fn gate_the_agent_drawer_lists_the_names_and_opens_the_highlighted_profile() {
    let fixture = Fixture::new("profile");
    fixture.install_agent("scout", "Reconnaissance", "Scout reads before it writes.");
    fixture.install_agent("writer", "Drafting", "Writer keeps sentences short.");
    let provider = FakeProvider::start(vec![Reply::text("Understood.")]);
    fixture.write_config(&config(&provider));

    let screen = fixture.on_a_terminal(
        &["run", "--no-setup", "--agent", "scout"],
        &[OPEN_THE_AGENT_DRAWER],
    );

    for name in ["scout", "writer"] {
        assert!(
            screen.contains(name),
            "the Agent drawer did not list `{name}`:\n{screen}"
        );
    }
    assert!(
        screen.contains("Reconnaissance"),
        "the Agent drawer showed no profile for the highlighted agent: the \
         name is supposed to link to it.\n{screen}"
    );
    assert!(
        screen.contains("Scout reads before it writes."),
        "the profile omitted the persona:\n{screen}"
    );
    assert!(
        !screen.contains("Writer keeps sentences short."),
        "the drawer showed the un-highlighted agent's profile too, so nothing \
         above is evidence that a name links to ITS profile:\n{screen}"
    );
}

#[test]
fn gate_the_profile_follows_the_cursor() {
    let fixture = Fixture::new("follows");
    fixture.install_agent("scout", "Reconnaissance", "Scout reads before it writes.");
    fixture.install_agent("writer", "Drafting", "Writer keeps sentences short.");
    let provider = FakeProvider::start(vec![Reply::text("Understood.")]);
    fixture.write_config(&config(&provider));

    let screen = fixture.on_a_terminal(
        &["run", "--no-setup", "--agent", "scout"],
        &[AGENT_DRAWER_ON_THE_NEXT_AGENT],
    );

    assert!(
        screen.contains("Writer keeps sentences short."),
        "arrowing onto `writer` did not open its profile:\n{screen}"
    );
    assert!(
        screen.contains("Running as agent `scout`"),
        "the session under test was not `scout`, so this proves nothing about \
         the cursor moving:\n{screen}"
    );
}
