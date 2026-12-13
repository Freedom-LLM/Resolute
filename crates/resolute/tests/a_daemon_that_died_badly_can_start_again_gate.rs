use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

use resolute::daemon::socket::{WhatIsAtThePath, acquire, what_is_at_the_path};

const THE_RULE: &str = "a socket file at the configured path is an obstacle only when something \
     is serving on it: a leftover from a daemon that stopped without tidying up is cleared and \
     bound, a daemon that is serving is left alone and said so, and anything that is not a socket \
     is the operator's file and is refused rather than deleted";

struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let base = match std::env::var_os("RESOLUTE_GATE_SCRATCH") {
            Some(chosen) => PathBuf::from(chosen),
            None => resolute::storage::scratch::root(),
        };
        let dir = base.join(format!(
            "died-badly-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the scratch directory");
        Scratch { dir }
    }

    fn path(&self) -> PathBuf {
        self.dir.join("resolute.sock")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_socket_left_by_a_daemon_that_stopped_badly_does_not_stop_the_next_one() {
    let scratch = Scratch::new("leftover");
    let path = scratch.path();

    let died = UnixListener::bind(&path).expect("the first daemon binds");
    drop(died);
    assert!(
        std::fs::symlink_metadata(&path).is_ok(),
        "this gate needs a socket file left behind and there is none, so it measures nothing"
    );
    assert!(
        UnixStream::connect(&path).is_err(),
        "something is still serving on the leftover, so this gate is measuring the wrong case"
    );
    assert!(
        matches!(what_is_at_the_path(&path), WhatIsAtThePath::ALeftoverSocket),
        "{THE_RULE}; a socket with nothing serving on it does not read as a leftover"
    );

    let runtime = tokio::runtime::Runtime::new().expect("a runtime to bind inside");
    let entered = runtime.enter();
    let started = acquire(&path, "resolute");
    drop(entered);
    assert!(
        started.is_ok(),
        "{THE_RULE}; a daemon could not start after one died without tidying up, so an \
         unclean stop needs a person before the product works again: {:?}",
        started.err().map(|why| why.to_string())
    );
}

#[test]
fn a_daemon_that_is_serving_is_not_replaced_and_is_named() {
    let scratch = Scratch::new("serving");
    let path = scratch.path();

    let serving = UnixListener::bind(&path).expect("the first daemon binds");
    assert!(
        matches!(what_is_at_the_path(&path), WhatIsAtThePath::ADaemonThatIsServing),
        "{THE_RULE}; a socket somebody is serving on does not read as served"
    );

    let second = acquire(&path, "resolute");
    let why = second
        .err()
        .map(|why| why.to_string())
        .unwrap_or_else(|| panic!("{THE_RULE}; a second daemon took a socket the first is serving"));
    assert!(
        why.contains("already serving"),
        "{THE_RULE}; the refusal did not say a daemon is already there: {why}"
    );
    assert!(
        why.contains("resolute daemon stop"),
        "{THE_RULE}; the refusal named nothing the operator can run about it: {why}"
    );
    assert!(
        UnixStream::connect(&path).is_ok(),
        "{THE_RULE}; the daemon that was serving lost its socket to the one that refused"
    );
    drop(serving);
}

#[test]
fn a_file_that_is_not_a_socket_is_refused_rather_than_deleted() {
    let scratch = Scratch::new("not-ours");
    let path = scratch.path();
    std::fs::write(&path, b"something the operator keeps here").expect("the operator's file");

    assert!(
        matches!(
            what_is_at_the_path(&path),
            WhatIsAtThePath::SomethingThatIsNotOurs
        ),
        "{THE_RULE}; a file that is not a socket read as one of ours"
    );
    let started = acquire(&path, "resolute");
    assert!(
        started.is_err(),
        "{THE_RULE}; the daemon took over a path holding a file that is not a socket"
    );
    assert_eq!(
        std::fs::read(&path).expect("the operator's file survives"),
        b"something the operator keeps here",
        "{THE_RULE}; the operator's file was deleted to make room for a socket"
    );
}

#[test]
fn control_an_empty_path_is_nothing_to_work_around() {
    let scratch = Scratch::new("empty");
    assert!(
        matches!(
            what_is_at_the_path(&scratch.path()),
            WhatIsAtThePath::Nothing
        ),
        "{THE_RULE}; a path with nothing at it did not read as empty, so every other case here \
         is being decided for the wrong reason"
    );
}
