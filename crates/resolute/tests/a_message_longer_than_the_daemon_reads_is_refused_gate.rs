use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;

use resolute::daemon::conn::{self, MOST_BYTES_IN_A_MESSAGE, TOO_LONG};
use resolute::daemon::perm::Broker;
use resolute::daemon::protocol::ClientMessage;
use resolute::daemon::registry::Registry;

struct Served {
    client: UnixStream,
    dir: std::path::PathBuf,
}

impl Drop for Served {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn a_daemon(tag: &str) -> Served {
    let dir = resolute::storage::scratch::root().join(format!(
        "long-line-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let home = dir.join("home");
    std::fs::create_dir_all(&home).expect("a home");
    let registry = Registry::new(home.clone(), Broker::new());
    let mcp = Arc::new(resolute::mcp::listen::Control::new(
        registry.clone(),
        resolute::storage::Layout::at(&home),
        resolute::mcp::provider::Settings::default(),
        resolute::storage::perms::Policy::default(),
    ));
    let (client, server) = UnixStream::pair().expect("a socket pair");
    std::thread::spawn(move || conn::serve(server, registry, mcp));
    Served { client, dir }
}

pub const LONG_ENOUGH_TO_MEAN_IT_NEVER_ANSWERS: std::time::Duration =
    std::time::Duration::from_secs(20);

fn answer(served: &Served, written: &[u8]) -> Option<String> {
    let listening = served.client.try_clone().expect("a read half");
    listening
        .set_read_timeout(Some(LONG_ENOUGH_TO_MEAN_IT_NEVER_ANSWERS))
        .expect("a deadline on the read");
    let (say, heard) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut reading = BufReader::new(listening);
        let mut line = String::new();
        let read = reading.read_line(&mut line);
        let _ = say.send(match read {
            Ok(_) => line,
            Err(_) => String::new(),
        });
    });
    let mut writing = served.client.try_clone().expect("a write half");
    let _ = writing.write_all(written);
    writing.flush().ok();
    match heard.recv_timeout(LONG_ENOUGH_TO_MEAN_IT_NEVER_ANSWERS * 2) {
        Ok(line) if line.is_empty() => None,
        Ok(line) => Some(line),
        Err(_) => None,
    }
}

#[test]
fn a_line_longer_than_the_daemon_reads_is_refused_in_words() {
    let served = a_daemon("refused");
    let mut hostile = vec![b'x'; MOST_BYTES_IN_A_MESSAGE + 4096];
    hostile.insert(0, b'{');
    let said = answer(&served, &hostile).unwrap_or_default();
    assert!(
        said.contains(TOO_LONG) || said.contains("longer than this daemon reads"),
        "a message with no end was read without a bound, so a caller decides how much \
         memory this daemon holds: {said}"
    );
}

#[test]
fn the_bound_is_taken_from_what_an_attachment_may_carry() {
    const { assert!(
        MOST_BYTES_IN_A_MESSAGE
            > resolute::daemon::dashboard::MAX_ATTACHMENT_BYTES * 2,
        "the bound is smaller than the hex of the largest attachment the product \
         accepts, so a file an operator is told they may attach cannot be sent"
    ) };
    const { assert!(
        MOST_BYTES_IN_A_MESSAGE < resolute::daemon::dashboard::MAX_ATTACHMENT_BYTES * 4,
        "the bound is far larger than anything the product sends, so it bounds nothing \
         an operator would notice"
    ) };
}

#[test]
fn control_an_ordinary_message_is_still_answered() {
    let served = a_daemon("ordinary");
    let sent = ClientMessage::Version;
    let said = answer(&served, format!("{}\n", sent.to_json()).as_bytes()).unwrap_or_default();
    assert!(
        said.contains("version"),
        "an ordinary message was not answered: {said}"
    );
}

#[test]
fn control_a_message_at_the_largest_size_the_product_sends_is_still_read() {
    let served = a_daemon("attachment");
    let bytes = vec![0u8; resolute::daemon::dashboard::MAX_ATTACHMENT_BYTES];
    let sent = ClientMessage::AttachFile {
        session_id: "s_nothing".to_string(),
        name: "big.bin".to_string(),
        bytes,
    };
    let said = answer(&served, format!("{}\n", sent.to_json()).as_bytes()).unwrap_or_default();
    assert!(
        !said.contains("longer than this daemon reads"),
        "an attachment at the ceiling the product itself advertises is refused for \
         being too long to read: {said}"
    );
    assert!(
        !said.is_empty(),
        "the daemon answered nothing at all to an attachment at its own ceiling"
    );
}
