mod common;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::Fixture;
use resolute::daemon::registry::Registry;
use resolute::daemon::{Daemon, DaemonSettings};
use resolute::storage::{Layout, perms::Policy};
use serde_json::{Value, json};

const DAEMONS: usize = 6;
const ROUNDS: usize = 3;
const PATIENCE: Duration = Duration::from_secs(60);

fn settings(layout: &Layout) -> DaemonSettings {
    DaemonSettings {
        layout: layout.clone(),
        shutdown_grace_secs: 0,
        max_concurrent_sessions: 10,
        max_concurrent_tool_executions: 20,
        session_memory_budget_mb: 512,
        total_memory_budget_mb: 4096,
        foreground: false,
        log_level: resolute::daemon::log::Level::Info,
        log_lifecycle: Default::default(),
        perms: Policy::default(),
        mcp: Default::default(),
        stores: resolute::storage::stores::Roots::under_home(layout),
        config: None,
    }
}

struct Client {
    stream: UnixStream,
    reader: BufReader<UnixStream>,
}

impl Client {
    fn connect(path: &std::path::Path) -> Self {
        let stream = UnixStream::connect(path).expect("the control socket takes a client");
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        Self {
            reader: BufReader::new(stream.try_clone().unwrap()),
            stream,
        }
    }

    fn answered(&mut self, message: Value) -> Value {
        writeln!(self.stream, "{message}").unwrap();
        self.stream.flush().unwrap();
        let deadline = Instant::now() + PATIENCE;
        while Instant::now() < deadline {
            let mut line = String::new();
            let read = self
                .reader
                .read_line(&mut line)
                .expect("the control socket stayed readable");
            assert!(read > 0, "the control socket closed before answering");
            let frame: Value = serde_json::from_str(&line).unwrap();
            if frame["type"] == "reply" {
                return frame;
            }
        }
        panic!("the control socket did not answer inside {PATIENCE:?}")
    }
}

fn waited_for(mut ready: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + PATIENCE;
    while Instant::now() < deadline {
        if ready() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    ready()
}

struct Held {
    daemon: Arc<Daemon>,
    runtime: Option<tokio::runtime::Runtime>,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.daemon.request_shutdown();
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_timeout(Duration::from_secs(5));
        }
    }
}

fn a_running_daemon(fixture: &Fixture) -> (Held, Layout) {
    fixture.write_config("[dashboard]\nenabled = false\n");
    let layout = Layout::at(fixture.home());
    let registry = Registry::new(fixture.home(), resolute::daemon::perm::Broker::new());
    let log = Arc::new(
        resolute::daemon::log::DaemonLog::open(&layout.daemon_log(), false).unwrap(),
    );
    let daemon = Arc::new(Daemon::with_registry(settings(&layout), log, registry));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let serving = daemon.clone();
    runtime.spawn(async move {
        let _ = serving.run().await;
    });
    (
        Held {
            daemon,
            runtime: Some(runtime),
        },
        layout,
    )
}

#[test]
fn every_daemon_restores_its_only_control_path_while_the_others_are_doing_the_same() {
    let mut fixtures = Vec::new();
    for n in 0..DAEMONS {
        fixtures.push(Fixture::new(&format!("socket-concurrent-{n}")));
    }

    let mut running = Vec::new();
    for fixture in &fixtures {
        running.push(a_running_daemon(fixture));
    }

    for (n, (_, layout)) in running.iter().enumerate() {
        assert!(
            waited_for(|| layout.socket().exists()),
            "daemon {n} never opened its control socket, so nothing here observed a \
             running daemon"
        );
    }

    let outcomes: Vec<Result<usize, String>> = std::thread::scope(|scope| {
        let handles: Vec<_> = running
            .iter()
            .enumerate()
            .map(|(n, (_, layout))| {
                let layout = layout.clone();
                scope.spawn(move || {
                    let mut client = Client::connect(&layout.socket());
                    for round in 0..ROUNDS {
                        std::fs::remove_file(layout.socket())
                            .map_err(|err| format!("daemon {n} round {round}: {err}"))?;
                        client.answered(json!({"type": "version"}));
                        if !waited_for(|| layout.socket().exists()) {
                            return Err(format!(
                                "daemon {n} did not restore its control path in round \
                                 {round} within {PATIENCE:?}, while {DAEMONS} daemons \
                                 were doing the same thing"
                            ));
                        }
                        let mut fresh = Client::connect(&layout.socket());
                        fresh.answered(json!({"type": "version"}));
                    }
                    Ok(n)
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });

    let refused: Vec<&String> = outcomes.iter().filter_map(|o| o.as_ref().err()).collect();
    if !refused.is_empty() {
        for (index, (_, layout)) in running.iter().enumerate() {
            eprintln!("daemon {index}: {}", common::reads::must_read(&layout.daemon_log()));
        }
    }
    assert!(
        refused.is_empty(),
        "the control path did not hold under concurrent daemons: {refused:?}"
    );
    assert_eq!(
        outcomes.len(),
        DAEMONS,
        "not every daemon was driven, so a clean result says nothing"
    );

    for (n, (_, layout)) in running.iter().enumerate() {
        let body = std::fs::read_to_string(layout.daemon_log()).unwrap();
        assert_eq!(
            body.matches("Recreated missing `daemon.socket_path`").count(),
            ROUNDS,
            "daemon {n} recreated its control path a different number of times than \
             it was asked to: {body}"
        );
    }
}
