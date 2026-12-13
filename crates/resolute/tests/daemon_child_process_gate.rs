#[path = "common/reads.rs"]
mod reads;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[path = "common/processes.rs"]
mod process_guard;
use process_guard::Owned;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let root = resolute::storage::scratch::root().join(format!(
            "daemon-child-{tag}-{}-{:?}",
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

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(BIN);
        command
            .args(args)
            .current_dir(self.project())
            .env("RESOLUTE_HOME", self.home())
            .env("NO_COLOR", "1");
        command
    }

    fn cli(&self, args: &[&str]) -> String {
        let out = self
            .command(args)
            .stdin(Stdio::null())
            .output()
            .expect("the binary did not run");
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
    }

    fn start_daemon(&self) -> Owned {
        Owned::adopt(
            self.command(&["daemon", "start"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("the binary did not run"),
        )
    }

    fn daemon_log(&self) -> String {
        reads::absent_or_read(&self.home().join("daemon.log"))
    }

    fn until(&self, what: &str, deadline: Duration, mut ready: impl FnMut(&Fixture) -> bool) {
        let stop = Instant::now() + deadline;
        while Instant::now() < stop {
            if ready(self) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!(
            "timed out waiting for {what}\n--- daemon.log ---\n{}\n--- home ---\n{:?}",
            self.daemon_log(),
            std::fs::read_dir(self.home())
                .map(|d| d.flatten().map(|e| e.file_name()).collect::<Vec<_>>())
                .unwrap_or_default()
        );
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn mode_of(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .unwrap_or_else(|err| panic!("no {}: {err}", path.display()))
        .permissions()
        .mode()
        & 0o777
}

#[test]
fn the_shipped_binary_starts_a_daemon_creates_its_home_and_stops_on_request() {
    let fixture = Fixture::new("lifecycle");

    let before = fixture.cli(&["daemon", "status"]);
    assert!(
        before.contains("state: stopped"),
        "`daemon status` must report a stopped daemon before one is started:\n{before}"
    );
    assert!(
        before.contains("resolute daemon start"),
        "the stopped status does not name the way to start it:\n{before}"
    );
    assert_eq!(
        before.contains("systemctl --user"),
        resolute::cli::client::how_to_start_the_daemon().contains("systemctl --user"),
        "the stopped status names systemctl where no unit is installed, or leaves it out where one is:\n{before}"
    );

    let mut child = fixture.start_daemon();
    fixture.until(
        "the daemon to open its socket",
        Duration::from_secs(20),
        |f| f.daemon_log().contains("listening on"),
    );

    let log = fixture.daemon_log();
    assert!(
        log.contains("first start: created"),
        "first start creates the home tree and nothing recorded it:\n{log}"
    );
    assert!(
        log.contains("config.toml"),
        "the first-start line does not say the config was written:\n{log}"
    );
    for directory in ["sessions", "memory", "skills", "modes", "agents"] {
        assert!(
            fixture.home().join(directory).is_dir(),
            "`daemon start` did not create the data directory `{directory}`"
        );
    }
    assert!(
        fixture.home().join("config.toml").is_file(),
        "`daemon start` did not write a config.toml"
    );

    let socket = fixture.home().join("resolute.sock");
    assert!(socket.exists(), "no socket at {}", socket.display());
    assert_eq!(
        mode_of(&socket),
        resolute::storage::perms::Policy::default().mode_for(resolute::storage::perms::Class::Data),
        "the daemon socket is not owner-only"
    );

    let pid_path = fixture.home().join("resolute.pid");
    let pid = std::fs::read_to_string(&pid_path)
        .unwrap_or_else(|err| panic!("no pidfile at {}: {err}", pid_path.display()));
    assert_eq!(
        pid.trim(),
        child.pid().to_string(),
        "the pidfile does not hold the process that is actually running"
    );
    let running = fixture.cli(&["daemon", "status"]);
    assert!(
        running.contains("state: running") && running.contains(&child.pid().to_string()),
        "`daemon status` does not report the running daemon or its pid:\n{running}"
    );

    let second = fixture.cli(&["daemon", "start"]);
    assert!(
        !second.contains("first start: created"),
        "a second start announced a first start:\n{second}"
    );
    assert!(
        !second.is_empty(),
        "a second `daemon start` said nothing at all about why it did not start"
    );

    let stop = fixture.cli(&["daemon", "stop"]);
    assert!(
        stop.contains("Daemon stopped."),
        "`daemon stop` did not report a stop:\n{stop}"
    );

    let status = child
        .wait()
        .expect("the daemon child could not be waited for");
    assert!(
        status.success(),
        "the daemon exited {status} rather than cleanly after SIGTERM\n--- log ---\n{}",
        fixture.daemon_log()
    );
    assert!(
        !pid_path.exists(),
        "the pidfile survived a graceful shutdown, so the next start cannot bind"
    );

    let after = fixture.cli(&["daemon", "status"]);
    assert!(
        after.contains("state: stopped"),
        "`daemon status` still reports a running daemon after it stopped:\n{after}"
    );
}

#[test]
fn stopping_a_daemon_that_is_not_running_is_not_an_error() {
    let fixture = Fixture::new("stopidle");
    let out = fixture.cli(&["daemon", "stop"]);
    assert!(
        out.contains("Daemon not running."),
        "`daemon stop` on a stopped daemon must say so:\n{out}"
    );
}
