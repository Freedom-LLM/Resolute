mod common;

use common::{FakeProvider, Fixture, Reply};
use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

fn start_detached(home: &std::path::Path, project: &std::path::Path) -> (Duration, String) {
    let mut socket = std::os::unix::net::UnixStream::connect(home.join("resolute.sock")).expect("the daemon socket");
    let asked = serde_json::json!({"type": "session.start", "project_path": project.display().to_string(), "model": "probe/model", "detach": true});
    let begun = Instant::now();
    socket.write_all(format!("{asked}\n").as_bytes()).unwrap();
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return (begun.elapsed(), "the daemon closed the connection".to_string());
        }
        let frame: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
        if frame["type"] == "reply" || frame["type"] == "error" {
            return (begun.elapsed(), frame.to_string());
        }
    }
}

#[test]
fn a_start_waiting_on_a_slow_server_does_not_hold_up_another_start() {
    let provider = FakeProvider::start(vec![Reply::text("Done."), Reply::text("Done.")]);
    let fixture = Fixture::new("slowstart");
    let package = fixture.project().join("slowpkg");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(
        package.join("resolute.toml"),
        "[plugin]\nname = \"slowplug\"\nversion = \"1.0.0\"\n\n[command]\nexec = \"sleep 30\"\ntimeout_sec = 6\n\n[permissions]\nfilesystem = \"none\"\n",
    )
    .unwrap();
    let installed = fixture.cli_stdin(
        &["plugins", "install", "--unconfined", package.to_str().unwrap()],
        &format!("{}\n", resolute::sandbox::catastrophic::CONFIRM_PHRASE),
    );
    assert!(installed.all().contains("Installed plugin `slowplug`"), "{}", installed.all());
    fixture.write_config(&format!(
        "[plugins.confinement]\nslowplug = \"unconfined\"\n\n[model]\nbackend = \"custom\"\nid = \"probe/model\"\nbase_url = \"{}\"\napi_key = \"tk-gate-slow-0001\"\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let (home, project) = (fixture.home(), fixture.project());
    let first = std::thread::spawn(move || start_detached(&home, &project));
    std::thread::sleep(Duration::from_millis(300));
    let (second_took, second_said) = start_detached(&fixture.home(), &fixture.project());
    let (first_took, first_said) = first.join().unwrap();
    println!("first start {first_took:?}, second start {second_took:?}");
    assert!(first_took >= Duration::from_secs(5), "the control: a start waiting on a server that takes 6 s took {first_took:?} ({first_said}), so nothing here was slow");
    assert!(
        second_took < Duration::from_secs(9),
        "a second start took {second_took:?} ({second_said}), so it waited behind the first one's server and then its own"
    );
}
