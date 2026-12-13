#[path = "common/processes.rs"]
mod process_guard;
use process_guard::Owned;

use std::io::Read;
use std::os::unix::io::{FromRawFd, OwnedFd};
use std::path::PathBuf;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

const WIZARD_LINE: &str = "Step 1: model";

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let root = resolute::storage::scratch::root().join(format!(
            "no-setup-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("project")).unwrap();
        Fixture { root }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    fn on_a_terminal(&self, args: &[&str]) -> String {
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
            std::thread::sleep(std::time::Duration::from_millis(500));
            let _ = keyboard.write_all(b"\x04");
            let _ = keyboard.flush();
        }

        let mut file = std::fs::File::from(master);
        let reader = std::thread::spawn(move || {
            let mut screen = Vec::new();
            let _ = file.read_to_end(&mut screen);
            screen
        });

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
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
        process_guard::stop_daemon(&self.home());
        String::from_utf8_lossy(&reader.join().expect("the pty reader panicked")).into_owned()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        process_guard::stop_daemon(&self.home());
        let _ = std::fs::remove_dir_all(&self.root);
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

#[test]
fn the_walkthrough_is_offered_on_a_fresh_install_without_the_flag() {
    let fixture = Fixture::new("control");
    let screen = fixture.on_a_terminal(&["run", "say hello"]);
    assert!(
        screen.contains(WIZARD_LINE),
        "the first-run wizard did not run on a fresh home:\n{screen}"
    );
}

#[test]
fn no_setup_skips_the_wizard_and_still_creates_the_home() {
    let fixture = Fixture::new("flag");
    let screen = fixture.on_a_terminal(&["run", "--no-setup", "say hello"]);

    assert!(
        !screen.contains(WIZARD_LINE),
        "`--no-setup` must skip all wizard prompts:\n{screen}"
    );
    assert!(
        !screen.contains("does not take"),
        "`resolute run --no-setup` is documented and the binary refused it:\n{screen}"
    );

    let config = fixture.home().join("config.toml");
    assert!(
        config.is_file(),
        "`--no-setup` must still create {}",
        config.display()
    );
    let body = std::fs::read_to_string(&config).unwrap();
    assert!(
        body.contains('#'),
        "the generated config is meant to be commented examples:\n{body}"
    );
    for directory in ["sessions", "memory", "skills", "modes", "agents"] {
        assert!(
            fixture.home().join(directory).is_dir(),
            "`--no-setup` must still create the data directory `{directory}`"
        );
    }
}

#[test]
fn a_piped_run_creates_the_config_too() {
    let fixture = Fixture::new("piped");
    let out = Command::new(BIN)
        .args(["run", "--no-setup"])
        .current_dir(fixture.project())
        .env("RESOLUTE_HOME", fixture.home())
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .expect("the binary did not run");
    let screen =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(
        !screen.contains("does not take"),
        "`--no-setup` was refused on a piped run:\n{screen}"
    );
    assert!(
        fixture.home().join("config.toml").is_file(),
        "a piped first run must still leave a config.toml behind:\n{screen}"
    );
}
