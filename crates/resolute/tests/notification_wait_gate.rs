#[path = "common/mcp.rs"]
mod mcp;

use std::io::Write;
use std::os::unix::net::UnixListener;
use std::time::{Duration, Instant};

fn observed(delay: Duration, trickle: bool, within: Duration) -> (bool, Duration) {
    let root = resolute::storage::scratch::root().join(format!(
        "notification-wait-{}-{:?}", std::process::id(), std::thread::current().id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("peer.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let peer = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let bytes = b"{\"jsonrpc\":\"2.0\",\"method\":\"fixture.ready\"}\n";
        if trickle {
            for byte in bytes {
                if socket.write_all(&[*byte]).is_err() { break; }
                std::thread::sleep(delay);
            }
        } else {
            std::thread::sleep(delay);
            let _ = socket.write_all(bytes);
        }
    });
    let mut client = mcp::Client::connect_waiting(&path, Duration::from_millis(500));
    let prior = client.read.get_ref().read_timeout().unwrap();
    let began = Instant::now();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        client.wait_for_notification("fixture.ready", within)
    }));
    let elapsed = began.elapsed();
    let restored = client.read.get_ref().read_timeout().unwrap();
    drop(client);
    peer.join().unwrap();
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(restored, prior, "the helper changed the next reader's socket timeout");
    if let Ok(frame) = &result { assert_eq!(frame["method"], "fixture.ready"); }
    eprintln!("notification trickle={trickle} accepted={} elapsed={elapsed:?}", result.is_ok());
    (result.is_ok(), elapsed)
}

#[test]
fn a_notification_inside_the_deadline_is_returned() {
    assert!(observed(Duration::ZERO, false, Duration::from_millis(500)).0);
}

#[test]
fn a_notification_after_the_deadline_is_refused_without_waiting_for_it() {
    let (accepted, elapsed) = observed(Duration::from_secs(1), false, Duration::from_millis(100));
    assert!(!accepted, "a notification sent after the deadline was accepted");
    assert!(elapsed < Duration::from_millis(750), "the helper waited past its notification deadline");
}

#[test]
fn partial_frame_bytes_do_not_restart_the_notification_deadline() {
    let (accepted, elapsed) = observed(Duration::from_millis(40), true, Duration::from_millis(100));
    assert!(!accepted, "a frame trickled beyond the deadline was accepted");
    assert!(elapsed < Duration::from_millis(750), "each frame byte restarted the deadline");
}
