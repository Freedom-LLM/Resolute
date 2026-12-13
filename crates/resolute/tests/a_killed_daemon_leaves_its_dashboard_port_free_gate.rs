use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod common;

use common::{processes, reads};

const THE_RULE: &str = "a daemon that is force-killed leaves no process holding its dashboard \
     listener, so the port it was serving is free the moment it dies, and a fresh daemon takes \
     the port it was configured for rather than silently serving the next one";

fn a_free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let port = listener.local_addr().expect("its address").port();
    drop(listener);
    port
}

fn scratch_root() -> PathBuf {
    match std::env::var_os("RESOLUTE_GATE_SCRATCH") {
        Some(chosen) => {
            let root = PathBuf::from(chosen);
            let _ = std::fs::create_dir_all(&root);
            root
        }
        None => resolute::storage::scratch::root(),
    }
}

struct Tree {
    root: PathBuf,
    dashboard_port: u16,
}

impl Tree {
    fn new(tag: &str) -> Tree {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let root = scratch_root().join(format!(
            "dashport-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).expect("the home directory");
        Tree {
            root,
            dashboard_port: a_free_port(),
        }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn socket(&self) -> PathBuf {
        self.home().join("resolute.sock")
    }

    fn daemon_log(&self) -> String {
        reads::absent_or_read(&self.home().join("daemon.log"))
    }

    fn write_config(&self) {
        std::fs::write(
            self.home().join("config.toml"),
            format!(
                "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1/none\"\napi_key = \"k\"\n\n[dashboard]\nport = {}\n",
                self.dashboard_port
            ),
        )
        .expect("the config");
    }

    fn start_daemon(&self) -> processes::Owned {
        let daemon = processes::Owned::adopt(
            std::process::Command::new(common::BIN)
                .args(["daemon", "start"])
                .current_dir(&self.root)
                .env("RESOLUTE_HOME", self.home())
                .env("NO_COLOR", "1")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("the daemon did not start"),
        );
        let deadline = Instant::now() + Duration::from_secs(20);
        while !self.socket().exists() {
            assert!(
                Instant::now() < deadline,
                "the daemon never opened its control socket"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while !self.daemon_log().contains("dashboard: serving") {
            assert!(
                Instant::now() < deadline,
                "the daemon never logged the dashboard as serving:\n{}",
                self.daemon_log()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        daemon
    }

    fn served_port(&self) -> Option<u16> {
        self.daemon_log()
            .lines().rfind(|line| line.contains("dashboard: serving"))
            .and_then(|line| line.rsplit(':').next())
            .and_then(|tail| tail.trim_end_matches('/').parse::<u16>().ok())
    }
}

fn a_non_test_process_holds(port: u16) -> Option<String> {
    let mine = std::process::id();
    let output = std::process::Command::new("ss")
        .args(["-ltnp"])
        .output()
        .expect("ss ran");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.contains(&format!(":{port} ")))
        .find(|line| !line.contains(&format!("pid={mine},")))
        .map(str::to_string)
}

fn sigkill(pid: u32) {
    let _ = std::process::Command::new("kill")
        .args(["-9", &pid.to_string()])
        .status();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Path::new(&format!("/proc/{pid}")).exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn port_is_bindable(port: u16) -> bool {
    match TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => {
            drop(listener);
            true
        }
        Err(_) => false,
    }
}

#[test]
fn a_sigkilled_daemon_leaves_its_dashboard_port_bindable() {
    let tree = Tree::new("kill");
    tree.write_config();
    let daemon = tree.start_daemon();
    let port = tree.dashboard_port;
    assert_eq!(
        tree.served_port(),
        Some(port),
        "the daemon did not serve the configured port to begin with"
    );
    assert!(
        a_non_test_process_holds(port).is_some(),
        "nothing held the dashboard port while the daemon was alive, so this measured nothing"
    );

    let pid = daemon.pid();
    sigkill(pid);

    let deadline = Instant::now() + Duration::from_secs(10);
    while !port_is_bindable(port) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    let holder = a_non_test_process_holds(port);
    let _ = daemon.pid();
    let _ = std::fs::remove_dir_all(&tree.root);
    assert!(
        holder.is_none(),
        "{THE_RULE}; after the daemon was SIGKILLed a process still held its dashboard port:\n{}",
        holder.unwrap()
    );
    assert!(
        port_is_bindable(port),
        "{THE_RULE}; the dashboard port could not be bound after the daemon was SIGKILLed, so a \
         descendant inherited the listener and outlived the daemon"
    );
}

#[test]
fn a_fresh_daemon_takes_the_port_it_was_configured_for() {
    let tree = Tree::new("reuse");
    tree.write_config();
    let first = tree.start_daemon();
    let port = tree.dashboard_port;
    assert_eq!(tree.served_port(), Some(port));

    sigkill(first.pid());
    let deadline = Instant::now() + Duration::from_secs(10);
    while !port_is_bindable(port) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = std::fs::remove_file(tree.socket());
    let _ = std::fs::remove_file(tree.home().join("resolute.pid"));

    let second = tree.start_daemon();
    let served = tree.served_port();
    sigkill(second.pid());
    let _ = std::fs::remove_dir_all(&tree.root);
    assert_eq!(
        served,
        Some(port),
        "{THE_RULE}; a fresh daemon served a different port than it was configured for, so the \
         operator's saved link points at a port nothing is serving"
    );
}
