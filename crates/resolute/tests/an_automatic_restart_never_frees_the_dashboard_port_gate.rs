use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

mod common;

use common::{processes, reads};

const THE_RULE: &str = "an automatic restart never lets go of the dashboard's listening port, so nothing \
     else on the machine can take the address an open page keeps retrying, and the restarted daemon \
     answers on exactly the port it held";

const MODEL: &str = "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1/none\"\napi_key = \"k\"\n";

struct Home {
    root: PathBuf,
}

impl Home {
    fn new(tag: &str) -> Home {
        let root = resolute::storage::scratch::root().join(format!("restart-port-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).expect("the home directory");
        std::fs::write(root.join("home").join("config.toml"), format!("{MODEL}\n[daemon]\nshutdown_grace_secs = 1\n")).expect("the config");
        Home { root }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn log(&self) -> String {
        reads::absent_or_read(&self.home().join("daemon.log"))
    }

    fn restart_log(&self) -> String {
        reads::absent_or_read(&self.home().join("restart.log"))
    }

    fn serving_lines(&self) -> Vec<String> {
        self.log().lines().filter(|line| line.contains("dashboard: serving http")).map(str::to_string).collect()
    }

    fn live_pid(&self) -> Option<u32> {
        let written = reads::absent_or_read(&resolute::storage::Layout::at(self.home()).pid());
        let pid: u32 = written.trim().parse().ok()?;
        // SAFETY: signal 0 is never delivered; it only asks whether the process exists.
        (unsafe { libc::kill(pid as i32, 0) } == 0).then_some(pid)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::process::Command::new(common::BIN)
            .args(["daemon", "stop"])
            .env("RESOLUTE_HOME", self.home())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn port_of(line: &str) -> Option<u16> {
    line.rsplit(':').next().and_then(|tail| tail.trim_end_matches('/').parse().ok())
}

fn wait_for(limit: Duration, mut ready: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if ready() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

struct Squatter {
    stop: Arc<AtomicBool>,
    tries: Arc<AtomicUsize>,
    worker: std::thread::JoinHandle<Option<TcpListener>>,
}

fn squat(port: u16) -> Squatter {
    let stop = Arc::new(AtomicBool::new(false));
    let tries = Arc::new(AtomicUsize::new(0));
    let worker = {
        let (stop, tries) = (stop.clone(), tries.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                tries.fetch_add(1, Ordering::SeqCst);
                if let Ok(taken) = TcpListener::bind(("127.0.0.1", port)) {
                    return Some(taken);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            None
        })
    };
    Squatter { stop, tries, worker }
}

#[test]
fn a_settings_save_that_restarts_the_daemon_never_frees_the_dashboard_port() {
    let home = Home::new("settings");
    let first = processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["daemon", "start"])
            .current_dir(&home.root)
            .env("RESOLUTE_HOME", home.home())
            .env("NO_COLOR", "1")
            .env_remove("NOTIFY_SOCKET")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the daemon starts"),
    );
    assert!(wait_for(Duration::from_secs(30), || home.serving_lines().len() == 1 && home.live_pid() == Some(first.pid())), "the daemon never served its dashboard:\n{}", home.log());
    let port = home.serving_lines().first().and_then(|line| port_of(line)).expect("the port the dashboard serves");
    assert!(TcpListener::bind(("127.0.0.1", port)).is_err(), "the control failed: port {port} could be bound while the daemon served it, so the squatter measures nothing");

    let squatter = squat(port);
    let client = resolute::cli::client::Client::connect(&resolute::storage::Layout::at(home.home()).socket()).expect("the control socket answers");
    client
        .send(&resolute::daemon::protocol::ClientMessage::SettingSet { key: "daemon.shutdown_grace_secs".into(), value: "2".into() })
        .expect("the restart-needing save is sent");

    let restarted = wait_for(Duration::from_secs(60), || {
        home.live_pid().is_some_and(|pid| pid != first.pid()) && (home.serving_lines().len() >= 2 || home.log().contains("dashboard did not start"))
    });
    let tries_through_the_restart = squatter.tries.load(Ordering::SeqCst);
    squatter.stop.store(true, Ordering::SeqCst);
    let taken = squatter.worker.join().expect("the squatter finishes");
    let served_after = home.serving_lines().get(1).and_then(|line| port_of(line));
    println!("dashboard port {port}; squatter tried {tries_through_the_restart} binds through the restart; restarted daemon served {served_after:?}");
    assert!(restarted, "the control failed: no restarted daemon served within 60 s, so nothing was measured.\ndaemon log:\n{}\nrestart log:\n{}", home.log(), home.restart_log());
    assert!(tries_through_the_restart > 100, "the control failed: the squatter tried only {tries_through_the_restart} binds, too few to have watched the restart");
    assert!(
        taken.is_none(),
        "{THE_RULE}; another process bound 127.0.0.1:{port} during the restart, so a page left open there would sign in to it, and the restarted daemon served {served_after:?}.\ndaemon log:\n{}",
        home.log()
    );
    assert_eq!(served_after, Some(port), "{THE_RULE}; the restarted daemon served another port than the one it held.\ndaemon log:\n{}", home.log());
    drop(first);
}

#[test]
fn a_restart_that_cannot_carry_the_listener_comes_back_on_its_port_or_not_at_all() {
    let home = Home::new("terminal");
    let first = processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["daemon", "start"])
            .current_dir(&home.root)
            .env("RESOLUTE_HOME", home.home())
            .env("NO_COLOR", "1")
            .env_remove("NOTIFY_SOCKET")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the daemon starts"),
    );
    assert!(wait_for(Duration::from_secs(30), || home.serving_lines().len() == 1 && home.live_pid() == Some(first.pid())), "the daemon never served its dashboard:\n{}", home.log());
    let port = home.serving_lines().first().and_then(|line| port_of(line)).expect("the port the dashboard serves");

    let squatter = squat(port);
    let restart = processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["daemon", "restart"])
            .current_dir(&home.root)
            .env("RESOLUTE_HOME", home.home())
            .env("NO_COLOR", "1")
            .env_remove("NOTIFY_SOCKET")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the restart runs"),
    );
    let restarted = wait_for(Duration::from_secs(60), || {
        home.live_pid() == Some(restart.pid()) && (home.serving_lines().len() >= 2 || home.log().contains("dashboard did not start"))
    });
    squatter.stop.store(true, Ordering::SeqCst);
    let taken = squatter.worker.join().expect("the squatter finishes");
    let served_after = home.serving_lines().get(1).and_then(|line| port_of(line));
    println!("dashboard port {port}; squatter took it: {}; restarted daemon served {served_after:?}", taken.is_some());
    assert!(restarted, "the control failed: no restarted daemon came up within 60 s.\ndaemon log:\n{}", home.log());
    match (&taken, served_after) {
        (None, Some(served)) => assert_eq!(served, port, "{THE_RULE}; nothing took the port, yet the restarted daemon served {served}"),
        (Some(_), None) => assert!(
            home.log().contains("did not move to another port") && home.log().contains("ss -ltnp"),
            "{THE_RULE}; with the port taken the restarted dashboard stayed off without naming why and who frees it:\n{}",
            home.log()
        ),
        (Some(_), Some(served)) => panic!("{THE_RULE}; another process took {port} during the restart and the restarted daemon walked to {served}, where nothing tells the open page, which keeps asking whatever holds {port}"),
        (None, None) => panic!("the restarted dashboard did not serve although nothing took its port:\n{}", home.log()),
    }
    drop(taken);
    drop(restart);
    drop(first);
}

#[test]
fn a_restart_with_no_daemon_running_starts_like_a_start_and_is_not_held_to_an_old_port() {
    let home = Home::new("cold");
    let elsewhere = TcpListener::bind(("127.0.0.1", 0)).expect("a port another program holds");
    let taken = elsewhere.local_addr().expect("its address").port();
    std::fs::write(home.home().join(resolute::daemon::carried::LISTENING_FILE), format!("127.0.0.1 {taken}\n")).expect("the record a daemon stopped long ago left");
    let restart = processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["daemon", "restart"])
            .current_dir(&home.root)
            .env("RESOLUTE_HOME", home.home())
            .env("NO_COLOR", "1")
            .env_remove("NOTIFY_SOCKET")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the restart runs"),
    );
    let started = wait_for(Duration::from_secs(60), || home.live_pid() == Some(restart.pid()) && (!home.serving_lines().is_empty() || home.log().contains("dashboard did not start")));
    let served = home.serving_lines().first().and_then(|line| port_of(line));
    println!("a record named {taken}, held elsewhere; the cold restart served {served:?}");
    assert!(started, "the control failed: no daemon came up within 60 s.\ndaemon log:\n{}", home.log());
    assert!(
        served.is_some_and(|port| port != taken) && !home.log().contains("did not move to another port"),
        "a `daemon restart` with no daemon running was held to port {taken} from a record left by an old daemon, and stayed off instead of starting as a start does:\n{}",
        home.log()
    );
    drop(elsewhere);
    drop(restart);
}
