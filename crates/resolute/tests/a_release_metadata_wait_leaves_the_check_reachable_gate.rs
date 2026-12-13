mod common;

#[path = "common/processes.rs"]
mod processes;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn wait_for(path: &Path) {
    let until = Instant::now() + Duration::from_secs(10);
    while !path.is_file() && Instant::now() < until { std::thread::sleep(Duration::from_millis(10)); }
    assert!(path.is_file(), "the trusted local release peer never reached {}", path.display());
}

#[test]
fn a_stalled_latest_body_releases_the_check_before_another_caller_times_out() { metadata_wait(false); }

#[test]
fn a_slow_redirect_chain_ends_within_the_same_metadata_deadline() { metadata_wait(true); }

fn metadata_wait(chain: bool) {
    if let Some(root) = std::env::var_os("RELEASE_WAIT_WORKER") {
        let root = PathBuf::from(root);
        let port = std::fs::read_to_string(root.join("ready")).unwrap();
        let base = format!("https://127.0.0.1:{}/releases", port.trim());
        let home = root.join("home");
        let first_home = home.clone();
        let first_base = base.clone();
        let (reported, done) = std::sync::mpsc::channel();
        let first = std::thread::spawn(move || {
            let result = resolute::daemon::updates::check_and_record(&first_home, &mut resolute::update::release::Https, Some(&first_base), "1.0.0", 1234, true);
            reported.send(result.clone()).unwrap();
            result
        });
        let ready_by = Instant::now() + Duration::from_secs(10);
        while !root.join("reading").is_file() && Instant::now() < ready_by {
            if let Ok(result) = done.try_recv() { panic!("the first check ended before the stalled body: {result:?}"); }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(root.join("reading").is_file(), "the actual check never reached the stalled body");
        let began = Instant::now();
        let second = resolute::daemon::updates::check_and_record(&home, &mut resolute::update::release::Https, Some(&base), "1.0.0", 1234, false);
        let elapsed = began.elapsed();
        assert!(elapsed < Duration::from_secs(27), "the metadata wait outlasted the second caller's useful lock window: {elapsed:?}, {second:?}");
        assert!(matches!(&second, resolute::update::CheckResult::Unanswered { why } if !why.contains("Another release check holds") && why.contains("operator")), "the second check did not read the completed failure record: {second:?}");
        assert!(matches!(first.join().unwrap(), resolute::update::CheckResult::Unanswered { .. }));
        assert_eq!(resolute::daemon::updates::known_releases(&home).check_failures, 1, "the waiting caller fetched the stalled peer a second time");
        println!("latest metadata: second caller answered from the failure record in {elapsed:?}");
        return;
    }
    let fixture = common::Fixture::new("release-wait");
    let cert = fixture.root.join("cert.pem");
    let key = fixture.root.join("key.pem");
    let made = Command::new("openssl").args(["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj", "/CN=localhost", "-addext", "subjectAltName=IP:127.0.0.1", "-addext", "basicConstraints=critical,CA:FALSE", "-keyout"]).arg(&key).arg("-out").arg(&cert).output().unwrap();
    assert!(made.status.success(), "the local TLS certificate was not made");
    let script = fixture.root.join("peer.py");
    std::fs::write(&script, r#"import http.server, ssl, sys, pathlib, time
root = pathlib.Path(sys.argv[1])
chain = sys.argv[2] == 'chain'
class Peer(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args): pass
    def do_GET(self):
        if chain and not self.path.endswith('/hop/2'):
            (root / 'reading').write_text('first request started')
            time.sleep(12)
            next_hop = '/hop/2' if self.path.endswith('/hop/1') else '/hop/1'
            self.send_response(302)
            self.send_header('Location', f'https://127.0.0.1:{self.server.server_port}{next_hop}')
            self.send_header('Content-Length', '0')
            self.end_headers()
            return
        self.send_response(200)
        self.send_header('Content-Length', '8')
        self.end_headers()
        self.wfile.write(b'9')
        self.wfile.flush()
        (root / 'reading').write_text('body started')
        time.sleep(45)
peer = http.server.HTTPServer(('127.0.0.1', 0), Peer)
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain(root / 'cert.pem', root / 'key.pem')
peer.socket = context.wrap_socket(peer.socket, server_side=True)
(root / 'ready').write_text(str(peer.server_port))
peer.serve_forever()
"#).unwrap();
    let _peer = processes::Owned::adopt(Command::new("python3").arg(&script).arg(&fixture.root).arg(if chain { "chain" } else { "body" }).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap());
    wait_for(&fixture.root.join("ready"));
    let case = if chain { "a_slow_redirect_chain_ends_within_the_same_metadata_deadline" } else { "a_stalled_latest_body_releases_the_check_before_another_caller_times_out" };
    let worker = processes::Owned::adopt(Command::new("timeout").args(["--kill-after=2", "60"]).arg(std::env::current_exe().unwrap()).args(["--exact", case, "--nocapture"]).env("RELEASE_WAIT_WORKER", &fixture.root).env("SSL_CERT_FILE", &cert).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
    let output = worker.output().unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(), "the actual release-check worker failed: {said}");
    assert!(said.contains("latest metadata: second caller answered"), "the worker measured no metadata lock behavior: {said}");
    println!("{said}");
}
