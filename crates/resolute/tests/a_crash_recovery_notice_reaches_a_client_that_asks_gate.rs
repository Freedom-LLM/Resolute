use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;

use resolute::daemon::conn;
use resolute::daemon::perm::Broker;
use resolute::daemon::registry::Registry;

const NOTICE: &str = "1 session recovered from crash: s_0123456789abcdef. Run `resolute resume <id>` to continue.";

fn connect(registry: &Registry, home: &std::path::Path) -> UnixStream {
    let mcp = Arc::new(resolute::mcp::listen::Control::new(
        registry.clone(),
        resolute::storage::Layout::at(home),
        resolute::mcp::provider::Settings::default(),
        resolute::storage::perms::Policy::default(),
    ));
    let (client, server) = UnixStream::pair().expect("a socket pair");
    let served = registry.clone();
    std::thread::spawn(move || conn::serve(server, served, mcp));
    client
        .set_read_timeout(Some(std::time::Duration::from_secs(20)))
        .expect("a deadline on the read");
    client
}

fn frames_until_the_answer(client: &UnixStream) -> Vec<serde_json::Value> {
    let mut reading = BufReader::new(client.try_clone().expect("a read half"));
    let mut frames = Vec::new();
    loop {
        let mut line = String::new();
        if reading.read_line(&mut line).unwrap_or(0) == 0 {
            return frames;
        }
        let frame: serde_json::Value = serde_json::from_str(&line).expect("a frame");
        let kind = frame["type"].as_str().unwrap_or_default().to_string();
        frames.push(frame);
        if kind == "reply" || kind == "error" {
            return frames;
        }
    }
}

#[test]
fn a_connection_that_never_asks_does_not_take_the_notice_from_the_one_that_does() {
    let dir = resolute::storage::scratch::root().join(format!("recovery-notice-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let home = dir.join("home");
    std::fs::create_dir_all(&home).expect("a home");
    let registry = Registry::new(home.clone(), Broker::new());
    registry.hold_recovery_notice(NOTICE.to_string());

    let probe = connect(&registry, &home);
    std::thread::sleep(std::time::Duration::from_millis(300));
    drop(probe);
    std::thread::sleep(std::time::Duration::from_millis(300));

    let asking = connect(&registry, &home);
    (&asking).write_all(b"{\"type\":\"daemon.status\"}\n").expect("a request");
    let frames = frames_until_the_answer(&asking);
    assert!(
        frames.iter().any(|frame| frame["type"] == "notice" && frame["message"] == NOTICE),
        "a connection that sent nothing took the crash-recovery notice, so the first client \
         that asked was never told which sessions were recovered: {frames:?}"
    );

    let later = connect(&registry, &home);
    (&later).write_all(b"{\"type\":\"daemon.status\"}\n").expect("a request");
    let again = frames_until_the_answer(&later);
    assert!(
        !again.iter().any(|frame| frame["type"] == "notice"),
        "the notice was told twice: {again:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
