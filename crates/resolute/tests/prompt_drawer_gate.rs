mod common;

use common::processes::Owned;
use common::{FakeProvider, Reply};

use std::io::Read;
use std::os::fd::OwnedFd;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

const BODY: &str = "Walk the checklist and say which step you are on.";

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
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
        Fixture { root }
    }

    fn home(&self) -> std::path::PathBuf {
        self.root.join("home")
    }

    fn project(&self) -> std::path::PathBuf {
        self.root.join("project")
    }

    fn write_config(&self, text: &str) {
        std::fs::write(self.home().join("config.toml"), text).unwrap();
    }

    fn cli(&self, args: &[&str]) -> (String, bool) {
        let out = Command::new(BIN)
            .args(args)
            .current_dir(self.project())
            .env("RESOLUTE_HOME", self.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
            .expect("the binary did not run");
        (
            String::from_utf8_lossy(&out.stdout).into_owned()
                + &String::from_utf8_lossy(&out.stderr),
            out.status.success(),
        )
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
                std::thread::sleep(std::time::Duration::from_millis(1200));
                let _ = keyboard.write_all(batch);
                let _ = keyboard.flush();
            }
            std::thread::sleep(std::time::Duration::from_millis(1200));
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
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn openpty() -> (OwnedFd, OwnedFd) {
    use std::os::fd::FromRawFd;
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

#[test]
fn a_pasted_prompt_reaches_the_input_field_and_what_is_typed_after_it_joins_it() {
    let fixture = Fixture::new("paste");
    let provider = FakeProvider::start(vec![Reply::text("Read it.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-drawer-0001\"\n",
        provider.base_url(),
    ));

    let (said, ok) = fixture.cli(&[
        "prompt",
        "new",
        "release checklist",
        "--category",
        "shipping",
        "--body",
        BODY,
    ]);
    assert!(ok, "the prompt was not stored:\n{said}");

    let screen = fixture.on_a_terminal(
        &["run", "--no-setup"],
        &[b"/prompts\r", b"1\r", b"1\r", b"1\r", b" and then stop.\r"],
    );
    let flat = screen.replace(['\r', '\n'], " ");

    assert!(
        flat.contains(BODY),
        "the prompt the operator chose never reached the input field, so the \
         paste is chosen and thrown away:\n{screen}"
    );
    assert!(
        flat.contains(&format!("{BODY} and then stop.")),
        "what the operator typed after the paste did not join it, so the field \
         did not carry the pasted text forward:\n{screen}"
    );
}

#[test]
fn the_drawer_offers_the_stored_prompt_under_its_own_category() {
    let fixture = Fixture::new("offered");
    let provider = FakeProvider::start(vec![Reply::text("Read it.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-drawer-0002\"\n",
        provider.base_url(),
    ));
    let (said, ok) = fixture.cli(&[
        "prompt",
        "new",
        "release checklist",
        "--category",
        "shipping",
        "--body",
        BODY,
    ]);
    assert!(ok, "the prompt was not stored:\n{said}");

    let screen = fixture.on_a_terminal(&["run", "--no-setup"], &[b"/prompts\r"]);
    assert!(
        screen.contains("shipping"),
        "the drawer did not offer the category the prompt is filed under, so \
         nothing after this proves anything about what it pastes:\n{screen}"
    );
}
