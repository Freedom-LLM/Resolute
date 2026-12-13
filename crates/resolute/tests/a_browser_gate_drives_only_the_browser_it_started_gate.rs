#[path = "common/enforcement.rs"]
mod enforcement;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

const DECOY_PORT: u16 = 9381;

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Decoy {
    port: u16,
    reached: Arc<AtomicUsize>,
    ours: bool,
}

impl Decoy {
    fn at(wanted: u16) -> Self {
        let reached = Arc::new(AtomicUsize::new(0));
        let Ok(listener) = TcpListener::bind(("127.0.0.1", wanted)) else {
            return Self { port: wanted, reached, ours: false };
        };
        let port = listener.local_addr().expect("an address").port();
        let counted = Arc::clone(&reached);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                counted.fetch_add(1, Ordering::SeqCst);
                let mut asked = [0u8; 2048];
                let read = stream.read(&mut asked).unwrap_or(0);
                let path = String::from_utf8_lossy(&asked[..read]).split_whitespace().nth(1).unwrap_or("/").to_string();
                let body = if path.starts_with("/json/version") {
                    format!("{{\"webSocketDebuggerUrl\": \"ws://127.0.0.1:{port}/devtools/browser/decoy\"}}")
                } else {
                    format!("[{{\"type\": \"page\", \"webSocketDebuggerUrl\": \"ws://127.0.0.1:{port}/devtools/page/decoy\"}}]")
                };
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        Self { port, reached, ours: true }
    }
}

fn tests_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests")
}

fn drive(script: &str) -> Option<(Option<i32>, String)> {
    let scratch = resolute::storage::scratch::root().join(format!(
        "browser-owned-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).expect("a scratch directory");
    let program = format!(
        "import json, sys\nsys.path.insert(0, {tests:?})\nimport cdp_launch\nPROFILE = {profile:?}\nLOG = {log:?}\n{script}",
        tests = tests_dir().display().to_string(),
        profile = scratch.join("profile").display().to_string(),
        log = scratch.join("chromium.log").display().to_string(),
    );
    let output = Command::new("timeout")
        .args(["--kill-after=5", "120", "python3", "-c", &program])
        .stdin(Stdio::null())
        .output()
        .expect("python3 runs the launcher");
    let _ = std::fs::remove_dir_all(&scratch);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    println!("exit {:?}\n{stdout}\n{stderr}", output.status.code());
    if output.status.code() == Some(3) {
        let why = stdout
            .lines()
            .find(|line| line.contains("\"stood_down\""))
            .and_then(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .map(|held| format!("Chromium could not be driven from this account: {}", held["stood_down"]["said"].as_str().unwrap_or("").trim()))
            .unwrap_or_else(|| "the launcher stood down without saying why".to_string());
        enforcement::may_stand_down(enforcement::REQUIRE_BROWSER, "the page in a real browser", &why, "this gate on an account whose home is under /home");
        return None;
    }
    Some((output.status.code(), stdout))
}

#[test]
fn a_browser_already_listening_on_the_decoy_port_is_not_the_one_driven() {
    let decoy = Decoy::at(DECOY_PORT);
    let Some((code, said)) = drive(
        "proc, page, port = cdp_launch.launch(PROFILE, LOG)\nprint(json.dumps({'port': port, 'page': page['webSocketDebuggerUrl']}))\ncdp_launch.close(proc)",
    ) else {
        return;
    };
    assert_eq!(code, Some(0), "the control failed: the launcher did not bring up its own browser:\n{said}");
    let line = said.lines().find(|line| line.contains("\"port\"")).expect("the launcher said which port it drove");
    let held: serde_json::Value = serde_json::from_str(line).expect("JSON");
    let port = held["port"].as_u64().expect("a port");
    let page = held["page"].as_str().expect("a page");
    assert_ne!(port, u64::from(decoy.port), "the launcher drove whatever listens on {}, which it did not start:\n{said}", decoy.port);
    assert!(page.starts_with(&format!("ws://127.0.0.1:{port}/devtools/page/")), "the page driven is not on the browser the launcher started:\n{said}");
    if decoy.ours {
        assert_eq!(decoy.reached.load(Ordering::SeqCst), 0, "the launcher spoke to the listener already on {}, which it did not start", decoy.port);
    }
}

#[test]
fn a_port_that_answers_as_another_browser_is_refused_rather_than_driven() {
    let decoy = Decoy::at(0);
    assert!(decoy.ours, "the control failed: no port could be bound for the decoy");
    let Some((code, said)) = drive(&format!(
        "cdp_launch.announced = lambda log_path, offset, proc: ({port}, '/devtools/browser/mine')\nproc, page, port = cdp_launch.launch(PROFILE, LOG)\nprint(json.dumps({{'drove': page['webSocketDebuggerUrl']}}))\ncdp_launch.close(proc)",
        port = decoy.port
    )) else {
        return;
    };
    assert!(!said.contains("\"drove\""), "the launcher drove a browser that answered as someone else's:\n{said}");
    assert_eq!(code, Some(4), "a browser that is not the launcher's was not refused:\n{said}");
    assert!(said.contains("\"browser_refused\""), "the refusal does not say why:\n{said}");
    assert!(decoy.reached.load(Ordering::SeqCst) > 0, "the control failed: the launcher never asked the port who answers there");
}
