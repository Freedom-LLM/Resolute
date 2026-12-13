#[path = "common/source.rs"]
mod source;

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use common::Fixture;

fn src_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in common::reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn held(fixture: &Fixture, body: &str) -> resolute::config::Config {
    fixture.write_config(body);
    resolute::config::load(&resolute::config::load::Paths {
        system_dir: fixture.root.join("nothing-here"),
        user_dir: fixture.home(),
        project_dir: fixture.root.join("nothing-here"),
    })
    .unwrap_or_else(|err| panic!("the configuration must load:\n{err}"))
}

const LISTED_KEYS_AT_LEAST: usize = 172;

fn rows_the_listing_has(listing: &str) -> usize {
    listing
        .lines()
        .filter(|line| line.starts_with(|c: char| !c.is_whitespace()) && line.contains(" = "))
        .count()
}

fn listed_defaults(listing: &str) -> BTreeMap<String, String> {
    listing
        .lines()
        .filter(|line| !line.starts_with(char::is_whitespace))
        .filter_map(|line| {
            let (key, rest) = line.split_once(" = ")?;
            let value = rest.split("  ").next().unwrap_or(rest).trim_end();
            Some((key.to_string(), value.to_string()))
        })
        .collect()
}

fn declared_defaults() -> BTreeMap<String, String> {
    let listing = resolute::config::schema::declared_listing();
    let defaults = listed_defaults(&listing);
    let rows = rows_the_listing_has(&listing);
    assert_eq!(
        defaults.len(),
        rows,
        "the configuration listing has {rows} key rows and {} were read from it, so a \
         default this gate looks up may be one it never read:\n{listing}",
        defaults.len()
    );
    assert!(
        defaults.len() >= LISTED_KEYS_AT_LEAST,
        "{} configuration keys were read from the listing and at least {LISTED_KEYS_AT_LEAST} \
         are declared, so the listing lost keys; a key removed on purpose lowers this floor:\n{listing}",
        defaults.len()
    );
    defaults
}

#[test]
fn one_layout_answers_where_the_daemons_own_files_are() {
    let fixture = Fixture::new("one-socket-answer");
    let config = held(
        &fixture,
        "[daemon]\nsocket_path = \"run/agent.sock\"\n\
         log_path = \"/var/log/resolute/daemon.log\"\npid_path = \"run/agent.pid\"\n",
    );
    let layout = resolute::storage::Layout::at(fixture.home()).as_configured(Some(&config));

    assert_eq!(layout.socket(), fixture.home().join("run/agent.sock"));
    assert_eq!(
        layout.daemon_log(),
        Path::new("/var/log/resolute/daemon.log"),
        "an absolute path an operator names is joined to the data root"
    );
    assert_eq!(layout.pid(), fixture.home().join("run/agent.pid"));
    assert_eq!(
        layout.rotated_log(1),
        Path::new("/var/log/resolute/daemon.log.1"),
        "a rotated log is written beside the live one rather than beside the default"
    );
    assert_eq!(
        layout.compressed_log(2),
        Path::new("/var/log/resolute/daemon.log.2.gz")
    );
}

#[test]
fn control_a_layout_built_without_a_configuration_answers_the_declared_default() {
    let fixture = Fixture::new("one-socket-default");
    let bare = resolute::storage::Layout::at(fixture.home());
    assert_eq!(
        bare.socket(),
        fixture.home().join(resolute::storage::SOCKET_FILE)
    );
    assert_eq!(
        bare.daemon_log(),
        fixture.home().join(resolute::storage::DAEMON_LOG_FILE)
    );
    assert_eq!(bare.pid(), fixture.home().join(resolute::storage::PID_FILE));

    let config = held(&fixture, "[model]\nid = \"test/model\"\n");
    let settled = resolute::storage::Layout::at(fixture.home()).as_configured(Some(&config));
    assert_eq!(
        settled.socket(),
        bare.socket(),
        "a configuration that names none of them moves one anyway"
    );
    let listed = declared_defaults();
    for (dotted, file) in [
        ("daemon.socket_path", resolute::storage::SOCKET_FILE),
        ("daemon.log_path", resolute::storage::DAEMON_LOG_FILE),
        ("daemon.pid_path", resolute::storage::PID_FILE),
    ] {
        assert_eq!(
            listed.get(dotted).map(String::as_str),
            Some(format!("\"{file}\"").as_str()),
            "`{dotted}` and the layout name different files, so `config defaults` \
             tells an operator something the build does not do"
        );
    }
}

#[test]
fn nothing_outside_the_layout_writes_one_of_these_names_by_hand() {
    let mut files = Vec::new();
    rust_files(&src_root(), &mut files);
    files.sort();
    assert!(
        files.len() > 100,
        "only {} sources were walked, so this reads almost nothing",
        files.len()
    );

    let mut offenders = Vec::new();
    for path in &files {
        let rel = path
            .strip_prefix(src_root())
            .unwrap_or(path)
            .display()
            .to_string();
        if rel == "storage/mod.rs" {
            continue;
        }
        let text = source::strip_test_blocks(&common::reads::must_read(path));
        for (number, line) in text.lines().enumerate() {
            for name in [
                resolute::storage::SOCKET_FILE,
                resolute::storage::PID_FILE,
                resolute::storage::DAEMON_LOG_FILE,
            ] {
                if line.contains(&format!("\"{name}\"")) {
                    offenders.push(format!("{rel}:{}  {}", number + 1, line.trim()));
                }
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "these build one of the daemon's own file names themselves, so an operator \
         who moves it is answered from one place and not the other:\n  {}",
        offenders.join("\n  ")
    );
}

#[test]
fn a_client_reaches_a_daemon_whose_socket_the_operator_moved() {
    let fixture = Fixture::new("one-socket-live");
    fixture.write_config("[daemon]\nsocket_path = \"run/agent.sock\"\n");
    let moved = fixture.home().join("run/agent.sock");

    let daemon = common::processes::Owned::adopt(
        std::process::Command::new(env!("CARGO_BIN_EXE_resolute"))
            .args(["daemon", "start"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the daemon did not start"),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !moved.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        moved.exists(),
        "the daemon did not open the socket the configuration names, so nothing \
         below measures a client reaching a moved one"
    );
    assert!(
        !fixture.home().join(resolute::storage::SOCKET_FILE).exists(),
        "the daemon opened the default socket as well, so a client could reach it \
         without ever reading the configuration"
    );

    let screen = fixture.cli(&["dashboard"]).all();
    assert!(
        !screen.contains("Daemon not running"),
        "a running daemon whose socket the operator moved is reported as absent, \
         and the operator is told to start a second one:\n{screen}"
    );

    daemon.stop();
}

#[test]
fn moving_the_log_does_not_give_the_daemon_a_second_data_root() {
    let fixture = Fixture::new("one-root-answer");
    fixture.write_config("[daemon]\nlog_path = \"elsewhere/daemon.log\"\n");
    let shadow = fixture.home().join("elsewhere");

    let daemon = common::processes::Owned::adopt(
        std::process::Command::new(env!("CARGO_BIN_EXE_resolute"))
            .args(["daemon", "start"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the daemon did not start"),
    );
    let moved = shadow.join("daemon.log");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !moved.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        moved.exists(),
        "the daemon did not write the log where the configuration puts it, so \
         nothing below measures what moving it does"
    );

    let beside: Vec<String> = common::reads::absent_or_list(&shadow)
        .iter()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with("daemon.log"))
        .collect();
    assert!(
        beside.is_empty(),
        "moving the daemon's log gave it a second data root beside the log, so the \
         sessions, the memory, the installed agents and the configuration a running \
         daemon reads are not the ones the operator has: {beside:?}"
    );
    assert!(
        fixture.home().join("sessions").is_dir(),
        "the real data root has no session directory, so the walk above is looking \
         at the wrong tree"
    );

    daemon.stop();
}
