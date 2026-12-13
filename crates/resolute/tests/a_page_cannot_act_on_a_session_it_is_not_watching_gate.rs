#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::Duration;

use resolute::daemon::browser::{Access, Browser, Surface};
use resolute::daemon::conn;
use resolute::daemon::perm::Broker;
use resolute::daemon::protocol::{ClientMessage, Reach};
use resolute::daemon::registry::Registry;

const PROTOCOL: &str = "crates/resolute/src/daemon/protocol.rs";
const CONN: &str = "crates/resolute/src/daemon/conn.rs";

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn read(rel: &str) -> String {
    source::strip_test_blocks(&reads::must_read(&repository_root().join(rel)))
}

fn body_of(source: &str, signature: &str) -> String {
    let at = source
        .find(signature)
        .unwrap_or_else(|| panic!("`{signature}` is nowhere in this file"));
    let tail = &source[at..];
    let open = tail
        .find('{')
        .unwrap_or_else(|| panic!("`{signature}` opens no body"));
    let mut depth = 0usize;
    for (at, byte) in tail[open..].char_indices() {
        match byte {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return tail[open..open + at + 1].to_string();
                }
            }
            _ => {}
        }
    }
    panic!("`{signature}` never closes")
}

struct Daemon {
    surface: Arc<Surface>,
    registry: Registry,
    broker: Broker,
    home: std::path::PathBuf,
    project: std::path::PathBuf,
    dir: std::path::PathBuf,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn a_daemon(tag: &str) -> Daemon {
    let dir = resolute::storage::scratch::root().join(format!(
        "page-reach-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let home = dir.join("home");
    let project = dir.join("proj");
    std::fs::create_dir_all(&home).expect("a home");
    std::fs::create_dir_all(&project).expect("a project");

    let broker = Broker::new();
    let registry = Registry::new(home.clone(), broker.clone());
    let layout = resolute::storage::Layout::at(&home);
    let mcp = Arc::new(resolute::mcp::listen::Control::new(
        registry.clone(),
        resolute::storage::Layout::at(&home),
        resolute::mcp::provider::Settings::default(),
        resolute::storage::perms::Policy::default(),
    ));
    let surface = Arc::new(Surface {
        registry: registry.clone(),
        mcp,
        stores: Arc::new(resolute::storage::stores::Roots::under_home(&layout)),
        policy: resolute::storage::perms::Policy::default(),
        access: Arc::new(Access::new(
            "a-launch-token-for-this-test".to_string(),
            Duration::from_secs(30),
        )),
    });
    Daemon {
        surface,
        registry,
        broker,
        home,
        project,
        dir,
    }
}

fn a_page(daemon: &Daemon) -> Arc<Browser> {
    let token = daemon
        .surface
        .access
        .exchange_launch_token(&daemon.surface.access.launch_token(), String::new())
        .expect("a launch link exchanges for a page token");
    let page = daemon
        .surface
        .access
        .find(&token)
        .expect("the daemon knows the token it just minted");
    page.now_from(Some(std::net::IpAddr::from([127, 0, 0, 1])));
    page.unlock_this_page();
    page
}

fn ask(daemon: &Daemon, page: &Arc<Browser>, message: &ClientMessage) -> serde_json::Value {
    daemon
        .surface
        .handle_one_message(page, &message.to_json().to_string())
}

fn refusal(answered: &serde_json::Value) -> Option<String> {
    answered
        .get("messages")?
        .as_array()?
        .iter()
        .find(|m| m.get("type").and_then(serde_json::Value::as_str) == Some("error"))
        .and_then(|m| m.get("message"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

fn a_session_one_page_is_watching(daemon: &Daemon, page: &Arc<Browser>) -> String {
    let started = ask(
        daemon,
        page,
        &ClientMessage::SessionStart {
            project_path: daemon.project.display().to_string(),
            model: String::new(),
            detach: true,
            task: None,
            asked: Default::default(),
            resume: None,
        },
    );
    let id = started["messages"]
        .as_array()
        .and_then(|messages| messages.first())
        .and_then(|first| first.get("data"))
        .and_then(|data| data.get("session_id"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    assert!(!id.is_empty(), "no session was started: {started:#?}");
    let attached = ask(
        daemon,
        page,
        &ClientMessage::SessionAttach {
            session_id: id.clone(),
            view: resolute::daemon::protocol::View::Events,
            cols: 80,
            rows: 24,
        },
    );
    assert!(
        refusal(&attached).is_none(),
        "the page that started the session could not attach to it: {attached:#?}"
    );
    id
}

fn everything_one_page_could_aim_at_another(session_id: &str) -> Vec<(&'static str, ClientMessage)> {
    vec![
        (
            "reading the transcript",
            ClientMessage::SessionEvents {
                session_id: session_id.to_string(),
                from_seq: None,
            },
        ),
        (
            "reading its Chronicle",
            ClientMessage::ChronicleSteps {
                session_id: session_id.to_string(),
                from_seq: None,
                limit: None,
                gaps: false,
            },
        ),
        (
            "reading the outstanding question",
            ClientMessage::Status {
                session_id: session_id.to_string(),
            },
        ),
        (
            "answering the outstanding question",
            ClientMessage::PermDecide {
                session_id: session_id.to_string(),
                call_id: "c1".to_string(),
                answer: resolute::daemon::protocol::Answer::Once,
                typed: None,
                reason: None,
            },
        ),
        (
            "withdrawing a grant",
            ClientMessage::GrantRevoke {
                session_id: session_id.to_string(),
                grant_id: "g1".to_string(),
            },
        ),
        (
            "putting a file in it",
            ClientMessage::AttachFile {
                session_id: session_id.to_string(),
                name: "planted.txt".to_string(),
                bytes: b"planted".to_vec(),
            },
        ),
        (
            "sending its conversation somewhere",
            ClientMessage::Deploy {
                session_id: session_id.to_string(),
                platform: "slack".to_string(),
                destination: "#anywhere".to_string(),
            },
        ),
        (
            "changing what it is allowed to do",
            ClientMessage::ModeSet {
                session_id: session_id.to_string(),
                mode: "rebel".to_string(),
                activate: true,
            },
        ),
        (
            "changing the model it serves",
            ClientMessage::ModelSet {
                session_id: session_id.to_string(),
                model: "other/model".to_string(),
            },
        ),
        (
            "typing into it",
            ClientMessage::Input {
                input_id: None, session_id: session_id.to_string(),
                text: "whatever".to_string(),
            },
        ),
        (
            "sending it keystrokes",
            ClientMessage::Keys {
                session_id: session_id.to_string(),
                bytes: b"y\r".to_vec(),
                typed: false,
            },
        ),
        (
            "redrawing it",
            ClientMessage::Resize {
                session_id: session_id.to_string(),
                cols: 1,
                rows: 1,
            },
        ),
        (
            "stopping its turn",
            ClientMessage::TurnStop {
                session_id: session_id.to_string(),
            },
        ),
        (
            "taking control of it",
            ClientMessage::ControlTake {
                session_id: session_id.to_string(),
            },
        ),
        (
            "detaching whoever holds it",
            ClientMessage::Detach {
                session_id: session_id.to_string(),
            },
        ),
    ]
}

#[test]
fn a_second_page_from_the_same_launch_link_is_refused_every_way_into_a_session_it_never_opened() {
    let daemon = a_daemon("stranger");
    let watching = a_page(&daemon);
    let stranger = a_page(&daemon);
    let session_id = a_session_one_page_is_watching(&daemon, &watching);

    for (what, message) in everything_one_page_could_aim_at_another(&session_id) {
        let answered = ask(&daemon, &stranger, &message);
        let said = refusal(&answered).unwrap_or_else(|| {
            panic!(
                "a page that never opened this session was allowed {what}, so one browser \
                 token reaches every session the daemon holds: {answered:#?}"
            )
        });
        assert!(
            said == conn::NOT_WATCHING || said == conn::NOT_ATTACHED,
            "{what} was refused for some other reason, so the refusal is incidental and \
             would go away the moment that reason did: {said}"
        );
    }
    let _ = daemon.registry.kill(&session_id, true);
}

#[test]
fn the_page_that_opened_the_session_is_not_refused_by_the_check_that_refuses_a_stranger() {
    let daemon = a_daemon("watching");
    let watching = a_page(&daemon);
    let session_id = a_session_one_page_is_watching(&daemon, &watching);

    for (what, message) in everything_one_page_could_aim_at_another(&session_id) {
        let answered = ask(&daemon, &watching, &message);
        if let Some(said) = refusal(&answered) {
            assert!(
                said != conn::NOT_WATCHING,
                "the page watching the session was told it is not watching it, so the \
                 dashboard cannot drive its own session: {what}"
            );
        }
    }
    let _ = daemon.registry.kill(&session_id, true);
}

#[test]
fn a_shell_on_the_control_socket_still_reaches_a_session_it_never_attached_to() {
    let daemon = a_daemon("shell");
    let watching = a_page(&daemon);
    let session_id = a_session_one_page_is_watching(&daemon, &watching);

    let (client, server) = UnixStream::pair().expect("a socket pair");
    let served = daemon.registry.clone();
    let mcp = Arc::new(resolute::mcp::listen::Control::new(
        served.clone(),
        resolute::storage::Layout::at(&daemon.home),
        resolute::mcp::provider::Settings::default(),
        resolute::storage::perms::Policy::default(),
    ));
    std::thread::spawn(move || conn::serve(server, served, mcp));

    let mut writing = client.try_clone().expect("a write half");
    let mut reading = BufReader::new(client);
    let sent = ClientMessage::Kill {
        session_id: session_id.clone(),
        force: true,
        reason: None,
    };
    writing
        .write_all(format!("{}\n", sent.to_json()).as_bytes())
        .expect("the daemon takes the line");
    writing.flush().ok();

    let mut line = String::new();
    reading
        .read_line(&mut line)
        .expect("the daemon answers the line");
    assert!(
        !line.contains(conn::NOT_WATCHING),
        "a shell that never attached was refused for not watching the session, which \
         refuses `resolute kill`, `resolute end`, `resolute detach` and \
         `resolute grants revoke` as every one of them sends on a fresh connection \
         without attaching: {line}"
    );
}

#[test]
fn every_message_that_names_a_session_is_classified_as_one_a_page_must_be_watching() {
    let protocol = read(PROTOCOL);
    let (_, declared) = protocol
        .split_once("pub enum ClientMessage {")
        .expect("the client messages are declared");
    let (declared, _) = declared
        .split_once("\n}\n")
        .expect("the declaration closes at the top level");

    let mut names_a_session: Vec<String> = Vec::new();
    let mut variant = String::new();
    for line in declared.lines() {
        let trimmed = line.trim();
        if trimmed.ends_with('{') {
            variant = trimmed.trim_end_matches(" {").to_string();
        }
        if trimmed.starts_with("session_id:") && !variant.is_empty() {
            names_a_session.push(variant.clone());
        }
    }
    assert!(
        names_a_session.len() > 10,
        "the declaration was not read, so this gate is asserting nothing: found {names_a_session:?}"
    );

    let row_action = "a row action the page offers on every session it lists, taken with \
         the checks `resolute kill`, `end`, `sessions clean` and the marks already get from \
         the terminal";
    let opens_the_watching: &[(&str, &str)] = &[
        (
            "SessionAttach",
            "attaching is how a page comes to be watching a session at all, so requiring it \
             to be watching already would leave the dashboard unable to open anything",
        ),
        ("End", row_action),
        ("Kill", row_action),
        ("ForgetSession", row_action),
        ("PinSession", row_action),
        ("RenameSession", row_action),
        ("ProjectCoordinator", row_action),
    ];

    let classified = body_of(&protocol, "pub fn reaches(&self) -> Reach<'_> {");
    let (gated, ungated) = classified
        .split_once("Reach::APageMustBeWatching(session_id)")
        .expect("something is classified as needing the page to be watching");
    for named in &names_a_session {
        let excused = opens_the_watching
            .iter()
            .find(|(variant, _)| variant == named);
        let named_in = |source: &str| {
            source.contains(&format!("ClientMessage::{named} "))
                || source.contains(&format!("ClientMessage::{named} {{"))
        };
        let is_gated = named_in(gated);
        match excused {
            Some((_, why)) => assert!(
                !is_gated,
                "`{named}` is written down here as a message that does not need the page \
                 to be watching, because {why} — and it is now gated, so this entry \
                 outlived what it excused and must come out"
            ),
            None => assert!(
                is_gated,
                "`{named}` carries a session id and is not classified as a message a page \
                 must be watching the session to send, so one browser token reaches it in \
                 every session the daemon holds"
            ),
        }
        let (row_actions, names_none) = ungated
            .split_once("Reach::ARowActionOnAnyListedSession(session_id)")
            .expect("the row actions are classified");
        assert!(
            excused.is_none_or(|(variant, _)| *variant == "SessionAttach") || named_in(row_actions),
            "`{named}` is excused as a row action and is not classified as one"
        );
        assert!(
            excused.is_some() || !named_in(names_none),
            "`{named}` carries a session id and is also classified as naming no session"
        );
    }
    for (variant, _) in opens_the_watching {
        assert!(
            names_a_session.iter().any(|named| named == variant),
            "`{variant}` is excused from needing the page to be watching, and it no longer \
             names a session at all, so the excuse is describing something that is gone"
        );
    }
}

#[test]
fn the_check_reads_the_classification_rather_than_a_list_of_its_own() {
    let conn = read(CONN);
    let guard = body_of(&conn, "fn a_client_that_may_not_reach_it(");
    let guard = guard.as_str();
    assert!(
        guard.contains("message.reaches()"),
        "the check does not read the classification every message carries, so a message \
         added later is gated only if somebody remembers to add it here too:\n{guard}"
    );
    assert!(
        guard.contains("Principal::ControlSocket => None"),
        "the control socket is not exempt, which refuses every session command the \
         terminal sends on a fresh connection:\n{guard}"
    );
    assert!(
        guard.contains("Principal::Page => Some(NOT_WATCHING)"),
        "a page is not refused a session it is not watching:\n{guard}"
    );

    let (_, handled) = conn
        .split_once("pub fn handle(")
        .expect("something handles a client message");
    let before_the_match = &handled[..handled
        .find("match message {")
        .expect("the handler matches on the message")];
    assert!(
        before_the_match.contains("a_client_that_may_not_reach_it(attachment, message)"),
        "the check does not run before the message is handled, so an arm added later \
         runs first and is gated afterwards, or not at all"
    );
}

#[test]
fn a_page_and_the_control_socket_are_told_apart_without_either_being_able_to_claim_it() {
    let conn = read(CONN);
    assert!(
        conn.contains("pub fn for_a_page_at(peer: String) -> Attachment")
            && conn.contains("pub fn on_the_control_socket_of(peer: String) -> Attachment"),
        "a connection cannot say which surface it is, so the guard has nothing to read"
    );
    assert!(
        !conn.contains("#[derive(Default)]\npub struct Attachment"),
        "an attachment can be built without saying which surface it belongs to, and a \
         default principal is one nobody chose"
    );
    let browser = read("crates/resolute/src/daemon/browser.rs");
    assert!(
        browser.contains("Attachment::for_a_page_at("),
        "a browser page is not built as a page, so it is treated as the operator's own \
         shell and every check that distinguishes them passes it through"
    );
}

#[test]
fn control_a_message_that_names_no_session_is_not_gated_on_watching_one() {
    let daemon = a_daemon("ungated");
    let stranger = a_page(&daemon);
    let answered = ask(&daemon, &stranger, &ClientMessage::List { all: true });
    assert!(
        refusal(&answered).is_none(),
        "a page cannot list sessions, so the dashboard has nothing to open: {answered:#?}"
    );
    assert_eq!(
        ClientMessage::List { all: true }.reaches(),
        Reach::NamesNoSession,
        "listing sessions is classified as naming one"
    );
}

#[test]
fn the_grant_record_names_the_connection_that_answered_and_not_a_label_it_sent() {
    let daemon = a_daemon("decider");
    let watching = a_page(&daemon);
    let session_id = a_session_one_page_is_watching(&daemon, &watching);

    let asking = daemon.broker.clone();
    let asked_in = session_id.clone();
    let question = std::thread::spawn(move || {
        asking.request(resolute::daemon::perm::Pending { needs_user_password: false,
            session_id: asked_in,
            call_id: "c1".to_string(),
            tool: "Write".to_string(),
            summary: "a file".to_string(),
            whole: "a file".to_string(),
            classification: "write".to_string(),
            sandbox: String::new(),
            grant_scope: "write:./**".to_string(),
            folder_scope: String::new(),
            facts: Vec::new(),
            details: Vec::new(),
            kind: "single".into(),
            heading: String::new(),
            confirm: false,
            answer: None,
            operator: None,
            reach: None,
        })
    });

    let asked_by = std::time::Instant::now();
    while daemon.broker.outstanding(&session_id).is_empty() {
        assert!(
            asked_by.elapsed() < Duration::from_secs(10),
            "the question was never raised, so nothing was answered"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    let question_id = daemon.broker.outstanding(&session_id)[0].call_id.clone();
    let answered = ask(
        &daemon,
        &watching,
        &ClientMessage::PermDecide {
            session_id: session_id.clone(),
            call_id: question_id,
            answer: resolute::daemon::protocol::Answer::Once,
            typed: None,
            reason: None,
        },
    );
    assert!(
        refusal(&answered).is_none(),
        "the page watching the session could not answer its question: {answered:#?}"
    );

    let outcome = question.join().expect("the question comes back answered");
    let resolute::daemon::perm::Outcome::Decided { operator, .. } = outcome else {
        panic!("the question was not decided: {outcome:?}");
    };
    assert_ne!(
        operator, "operator",
        "the record names a flat label every client shares, so an answer from a page \
         cannot be told from one typed at the terminal"
    );
    assert!(
        operator.contains("dashboard"),
        "a question answered from a page is not recorded as answered from a page, so \
         the log cannot say which surface allowed the call: {operator}"
    );

    let _ = daemon.registry.kill(&session_id, true);
}

#[test]
fn a_client_cannot_put_its_own_name_on_a_decision() {
    let protocol = read(PROTOCOL);
    let declared = body_of(&protocol, "pub enum ClientMessage {");
    for variant in ["PermDecide", "GrantRevoke"] {
        let at = declared
            .find(&format!("{variant} {{"))
            .unwrap_or_else(|| panic!("`{variant}` is not declared"));
        let tail = &declared[at..];
        let closes = tail.find("},").unwrap_or(tail.len());
        assert!(
            !tail[..closes].contains("operator"),
            "`{variant}` carries an operator the client fills in, so the name in the \
             permission record is whatever the caller typed rather than who it was"
        );
    }

    let conn = read(CONN);
    let handled = body_of(&conn, "pub fn handle(");
    assert!(
        handled.contains("&attachment.decided_by()"),
        "the daemon does not stamp the decision with the connection that made it"
    );
}

fn a_session_nobody_is_watching(daemon: &Daemon) -> String {
    let opener = a_page(daemon);
    let id = a_session_one_page_is_watching(daemon, &opener);
    let _ = ask(daemon, &opener, &ClientMessage::Detach { session_id: id.clone() });
    id
}

fn answered_data(answered: &serde_json::Value) -> Option<serde_json::Value> {
    answered
        .get("messages")?
        .as_array()?
        .iter()
        .find(|m| m.get("type").and_then(serde_json::Value::as_str) == Some("reply"))
        .and_then(|m| m.get("data"))
        .cloned()
}

#[test]
fn a_row_action_from_any_page_is_taken_on_any_session_it_lists() {
    let daemon = a_daemon("rowactions");
    let session_id = a_session_nobody_is_watching(&daemon);
    let stranger = a_page(&daemon);

    for (what, message) in [
        ("pinning it", ClientMessage::PinSession { session_id: session_id.clone(), pinned: true }),
        ("renaming it", ClientMessage::RenameSession { session_id: session_id.clone(), label: "renamed from a row".to_string() }),
    ] {
        let answered = ask(&daemon, &stranger, &message);
        assert!(
            refusal(&answered).is_none() && answered_data(&answered).is_some(),
            "{what} from a page that lists the session and is not watching it was refused: {answered:#?}"
        );
    }
    let marks = reads::must_read(&resolute::daemon::marks::marks_file(&resolute::storage::Layout::at(&daemon.home)));
    assert!(marks.contains("renamed from a row"), "the rename was answered and not kept: {marks}");

    let running = ask(&daemon, &stranger, &ClientMessage::ForgetSession { session_id: session_id.clone() });
    let said = refusal(&running).unwrap_or_else(|| panic!("a running session was deleted from a row: {running:#?}"));
    assert!(
        said.contains("still running") && said != conn::NOT_WATCHING,
        "deleting a running session was refused for the wrong reason: {said}"
    );

    let killed = ask(&daemon, &stranger, &ClientMessage::Kill { session_id: session_id.clone(), force: true, reason: None });
    assert!(
        refusal(&killed).is_none(),
        "Stop now from a page that lists the session was refused: {killed:#?}"
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let deleted = loop {
        let answered = ask(&daemon, &stranger, &ClientMessage::ForgetSession { session_id: session_id.clone() });
        if refusal(&answered).is_none() || std::time::Instant::now() > deadline {
            break answered;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(
        refusal(&deleted).is_none(),
        "Delete on an ended row was refused from the page: {:?}",
        refusal(&deleted)
    );
    assert!(
        !resolute::storage::Layout::at(&daemon.home).session(&session_id).exists(),
        "Delete was answered and the session is still on disk"
    );
    let again = ask(&daemon, &stranger, &ClientMessage::ForgetSession { session_id: session_id.clone() });
    let said = refusal(&again).unwrap_or_default();
    assert!(said.contains("no session"), "deleting a session that is gone said: {said:?}");
}

#[test]
fn stop_from_a_row_ends_a_session_the_page_is_not_watching() {
    let daemon = a_daemon("rowend");
    let session_id = a_session_nobody_is_watching(&daemon);
    let stranger = a_page(&daemon);
    let ended = ask(&daemon, &stranger, &ClientMessage::End { session_id: session_id.clone() });
    assert!(
        refusal(&ended).is_none(),
        "Stop session from a page that lists it was refused: {ended:#?}"
    );
    let _ = daemon.registry.kill(&session_id, true);
}

#[test]
fn a_stop_of_a_session_whose_turn_already_ended_writes_its_ending() {
    let daemon = a_daemon("stop-after-settle");
    let session_id = a_session_nobody_is_watching(&daemon);
    let layout = resolute::storage::Layout::at(&daemon.home);
    resolute::daemon::sessions::SessionSupervisor::detach_remaining(&daemon.registry);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        let state = resolute::session::Meta::read(&layout, &session_id).map(|meta| meta.state);
        if state == Some(resolute::session::state::State::Detached) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the session never settled as detached, so nothing here was measured: {state:?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(300));
    let stranger = a_page(&daemon);

    let killed = ask(&daemon, &stranger, &ClientMessage::Kill { session_id: session_id.clone(), force: true, reason: None });
    assert!(refusal(&killed).is_none(), "Stop now was refused: {killed:#?}");
    assert_eq!(
        resolute::session::Meta::read(&layout, &session_id).map(|meta| meta.state),
        Some(resolute::session::state::State::Killed),
        "a stop answered as done left the session's own record saying it was not stopped"
    );
    let deleted = ask(&daemon, &stranger, &ClientMessage::ForgetSession { session_id: session_id.clone() });
    assert!(
        refusal(&deleted).is_none(),
        "Delete right after a stop that was answered as done was refused: {:?}",
        refusal(&deleted)
    );
}

#[test]
fn an_end_of_a_session_whose_turn_already_ended_says_what_does_work() {
    let daemon = a_daemon("end-after-settle");
    let session_id = a_session_nobody_is_watching(&daemon);
    let layout = resolute::storage::Layout::at(&daemon.home);
    resolute::daemon::sessions::SessionSupervisor::detach_remaining(&daemon.registry);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        let state = resolute::session::Meta::read(&layout, &session_id).map(|meta| meta.state);
        if state == Some(resolute::session::state::State::Detached) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the session never settled as detached, so nothing here was measured: {state:?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(300));
    let stranger = a_page(&daemon);

    let ended = ask(&daemon, &stranger, &ClientMessage::End { session_id: session_id.clone() });
    let said = refusal(&ended).unwrap_or_else(|| {
        panic!("an end of a session with no turn left to finish was answered as accepted: {ended:#?}")
    });
    assert!(
        said.contains(&format!("resolute kill {session_id}")) && said.contains(&format!("resolute resume {session_id}")),
        "the refusal does not say what does work from here: {said}"
    );
    assert_eq!(
        resolute::session::Meta::read(&layout, &session_id).map(|meta| meta.state),
        Some(resolute::session::state::State::Detached),
        "a refused end changed the session's record"
    );
}
