mod common;

use common::{Fixture, processes::Owned};

fn install_agent(fixture: &Fixture, name: &str) {
    let dir = fixture.root.join(format!("pkg-{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\npersona = \"It checks.\"\n\n\
             [runtime]\nmodel = \"test/model\"\n\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n"
        ),
    )
    .unwrap();
    let installed = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(installed.ok, "agent install failed: {}", installed.all());
}

#[test]
fn a_count_the_command_cannot_obtain_is_reported_as_one_it_cannot_obtain() {
    let fixture = Fixture::new("agent-status-count");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    install_agent(&fixture, "scout");

    assert!(
        !fixture.home().join("resolute.sock").exists(),
        "a daemon is listening, so this cannot show what the command says \
         without one"
    );

    let said = fixture.cli(&["agent", "status", "scout"]).all();
    let line = said
        .lines()
        .find(|line| line.starts_with("daemon sessions:"))
        .unwrap_or_else(|| panic!("no session count is reported at all:\n{said}"));

    assert!(
        !line.contains(": 0") && !line.contains(":  0"),
        "with nothing to ask, the command reported a count as a fact: {line}"
    );
    assert!(
        line.contains("cannot be told"),
        "the operator is not told the count is unavailable: {line}"
    );
    assert!(
        line.contains("Daemon not running"),
        "the refusal does not say what could not be reached, so it does not say \
         who can fix it: {line}"
    );
}

#[test]
fn the_state_and_the_session_count_do_not_agree_by_both_being_invented() {
    let fixture = Fixture::new("agent-status-agree");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    install_agent(&fixture, "scout");

    let said = fixture.cli(&["agent", "status", "scout"]).all();
    let state = said
        .lines()
        .find(|line| line.starts_with("state:"))
        .unwrap_or_else(|| panic!("no state is reported:\n{said}"));

    assert!(
        state.contains("registered"),
        "the state is read from the index and says something else: {state}"
    );
    let count = said
        .lines()
        .find(|line| line.starts_with("daemon sessions:"))
        .unwrap_or_else(|| panic!("no session count is reported:\n{said}"));
    assert!(
        count.contains("cannot be told"),
        "the state was read and the count was invented beside it: {count}"
    );
}

fn start_daemon(fixture: &Fixture) -> Owned {
    Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["daemon", "start"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the daemon did not start"),
    )
}

#[test]
fn a_count_the_daemon_can_answer_is_the_daemon_s_answer() {
    let fixture = Fixture::new("agent-status-asked");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    install_agent(&fixture, "scout");

    let _daemon = start_daemon(&fixture);
    let socket = fixture.home().join("resolute.sock");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline && !socket.exists() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        socket.exists(),
        "the daemon did not open its socket, so nothing here asks it anything"
    );

    let said = fixture.cli(&["agent", "status", "scout"]).all();
    let line = said
        .lines()
        .find(|line| line.starts_with("daemon sessions:"))
        .unwrap_or_else(|| panic!("no session count is reported at all:\n{said}"));

    assert!(
        !line.contains("cannot be told"),
        "a daemon is listening and the count was not obtained from it: {line}"
    );
    let count: u64 = line
        .trim_start_matches("daemon sessions:")
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("the count is not a number: {line}"));
    assert_eq!(
        count, 0,
        "the daemon is running nothing for this agent and reported {count}"
    );
}

#[test]
fn a_session_run_in_a_terminal_is_counted_where_it_is_recorded() {
    let fixture = Fixture::new("agent-status-terminal");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    install_agent(&fixture, "scout");
    let mut session = resolute::session::live::LiveSession::start(
        &resolute::storage::Layout::at(fixture.home()),
        resolute::storage::perms::Policy::default(),
        4096,
        fixture.project().to_str().unwrap(),
        "test/model",
        serde_json::Map::new(),
        Some("scout"),
        None,
        None,
        None,
    )
    .unwrap();
    session
        .transition(resolute::session::state::State::Running, resolute::session::state::Reason::OperatorInitiated)
        .unwrap();

    let said = fixture.cli(&["agent", "status", "scout"]).all();
    let running = said
        .lines()
        .find(|line| line.starts_with("running sessions:"))
        .unwrap_or_else(|| panic!("no count of running sessions is reported:\n{said}"));
    assert!(
        running.trim_start_matches("running sessions:").trim().starts_with("1 "),
        "a session of this agent running in a terminal is recorded on disk and the \
         status says none is running: {running}"
    );
    drop(session);
}
