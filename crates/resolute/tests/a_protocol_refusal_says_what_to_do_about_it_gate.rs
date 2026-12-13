use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;

use resolute::daemon::conn;
use resolute::daemon::perm::Broker;
use resolute::daemon::registry::Registry;

const THE_RULE: &str = "a refusal an operator reads names what is wrong, which build refused it, \
     and a command that does something about it, and it is one sentence per thought rather than a \
     sentence with two endings";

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
        "refusal-copy-{tag}-{}-{:?}",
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

const LONG_ENOUGH_TO_MEAN_IT_NEVER_ANSWERS: std::time::Duration =
    std::time::Duration::from_secs(20);

fn answer(served: &Served, written: &str) -> String {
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
    let _ = writing.write_all(written.as_bytes());
    writing.flush().ok();
    heard
        .recv_timeout(LONG_ENOUGH_TO_MEAN_IT_NEVER_ANSWERS * 2)
        .unwrap_or_default()
}

fn said_to_the_operator(line: &str) -> String {
    let parsed: serde_json::Value = serde_json::from_str(line.trim())
        .unwrap_or_else(|why| panic!("the daemon answered something that is not a frame: {why}"));
    parsed
        .get("message")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_else(|| panic!("the refusal carried no message for a person to read: {parsed}"))
        .to_string()
}

#[test]
fn a_message_type_the_daemon_does_not_answer_says_which_build_refused_it() {
    let served = a_daemon("unknown-type");
    let said = said_to_the_operator(&answer(
        &served,
        "{\"type\":\"a-type-no-build-of-this-answers\"}\n",
    ));

    assert!(
        said.contains("a-type-no-build-of-this-answers"),
        "{THE_RULE}; the refusal did not name the message type it refused: {said}"
    );
    assert!(
        said.contains(env!("CARGO_PKG_VERSION")),
        "{THE_RULE}; the refusal did not say which build refused it, so an operator holding two \
         of them cannot tell which one answered: {said}"
    );
    assert!(
        said.contains("resolute daemon start"),
        "{THE_RULE}; the refusal named nothing the operator can run about it: {said}"
    );
}

#[test]
fn a_refusal_the_operator_reads_does_not_end_twice() {
    let served = a_daemon("one-ending");
    let said = said_to_the_operator(&answer(
        &served,
        "{\"type\":\"a-type-no-build-of-this-answers\"}\n",
    ));

    assert!(
        !said.contains(".."),
        "{THE_RULE}; the refusal ends a sentence twice, which is what happens when copy that \
         already ends is ended again by whatever wraps it: {said}"
    );
    assert!(
        said.ends_with('.'),
        "{THE_RULE}; the refusal does not end a sentence at all: {said}"
    );
}

#[test]
fn control_a_terse_parse_failure_is_still_ended_by_the_wrapper() {
    let served = a_daemon("terse");
    let said = said_to_the_operator(&answer(&served, "{not json at all}\n"));

    assert!(
        said.starts_with("Malformed message: "),
        "{THE_RULE}; a parse failure stopped being introduced as one: {said}"
    );
    assert!(
        said.ends_with('.') && !said.contains(".."),
        "{THE_RULE}; a refusal whose own text does not end a sentence was left without one, or \
         given two: {said}"
    );
}
