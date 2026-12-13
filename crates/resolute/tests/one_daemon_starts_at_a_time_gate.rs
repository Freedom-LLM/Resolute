use std::io::Read;
use std::net::TcpListener;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn home(tag: &str) -> PathBuf {
    let dir = resolute::storage::scratch::root().join(format!("one-start-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn start(home: &Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_resolute"))
        .args(["daemon", "start"])
        .env("RESOLUTE_HOME", home)
        .current_dir(home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn answers(home: &Path) -> bool {
    UnixStream::connect(home.join("resolute.sock")).is_ok()
}

fn wait_for(what: &str, seconds: u64, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < deadline {
        if ready() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("{what} within {seconds}s");
}

fn stop(home: &Path, children: &mut [Child]) {
    let _ = Command::new(env!("CARGO_BIN_EXE_resolute"))
        .args(["daemon", "stop"])
        .env("RESOLUTE_HOME", home)
        .stdin(Stdio::null())
        .output();
    for child in children.iter_mut() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn counting_listener() -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let count = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&count);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            seen.fetch_add(1, Ordering::SeqCst);
            std::thread::spawn(move || {
                let mut sink = [0u8; 4096];
                let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
                let _ = stream.read(&mut sink);
            });
        }
    });
    (port, count)
}

#[test]
fn a_second_start_while_one_runs_refuses_before_it_connects_anything() {
    let home = home("second");
    let (port, connected) = counting_listener();
    std::fs::write(
        home.join("config.toml"),
        format!("[mcp.servers.watched]\ntransport = \"sse\"\nurl = \"http://127.0.0.1:{port}/sse\"\nscope = \"global\"\nauto_connect = true\n"),
    )
    .unwrap();
    let mut first = start(&home);
    wait_for("the first daemon did not answer", 30, || answers(&home));
    wait_for("the first daemon never reached its global MCP server, so nothing here measures a second one", 20, || connected.load(Ordering::SeqCst) > 0);
    std::thread::sleep(Duration::from_millis(500));
    let before = connected.load(Ordering::SeqCst);
    let began = Instant::now();
    let second = Command::new(env!("CARGO_BIN_EXE_resolute"))
        .args(["daemon", "start"])
        .env("RESOLUTE_HOME", &home)
        .current_dir(&home)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let took = began.elapsed();
    std::thread::sleep(Duration::from_millis(1500));
    let after = connected.load(Ordering::SeqCst);
    let said = String::from_utf8_lossy(&second.stderr).into_owned();
    stop(&home, std::slice::from_mut(&mut first));
    let _ = std::fs::remove_dir_all(&home);
    assert!(!second.status.success(), "a second start reported success: {said}");
    assert!(said.contains("already running"), "{said}");
    assert!(took < Duration::from_secs(10), "the refused start took {took:?}");
    assert_eq!(after, before, "the refused start connected the global MCP server before refusing ({before} connections, then {after})");
}

#[test]
fn two_starts_at_once_over_a_leftover_socket_leave_one_daemon_that_answers() {
    for round in 0..5 {
        let home = home(&format!("race{round}"));
        drop(UnixListener::bind(home.join("resolute.sock")).unwrap());
        let mut both = vec![start(&home), start(&home)];
        wait_for("neither start answered", 30, || answers(&home));
        std::thread::sleep(Duration::from_secs(3));
        let running: Vec<u32> = both.iter_mut().filter_map(|child| child.try_wait().unwrap().is_none().then(|| child.id())).collect();
        let served = answers(&home);
        stop(&home, &mut both);
        let _ = std::fs::remove_dir_all(&home);
        assert!(served, "round {round}: no daemon answers on the socket path");
        assert_eq!(running.len(), 1, "round {round}: {} daemons kept running for one data directory: {running:?}", running.len());
    }
}
