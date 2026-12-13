#[path = "common/processes.rs"]
mod processes;

#[path = "common/reads.rs"]
mod reads;

use resolute::daemon::modeswitch;

fn a_layout(tag: &str) -> resolute::storage::Layout {
    let dir = resolute::storage::scratch::root().join(format!(
        "browser-session-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&dir).expect("a home");
    processes::scratch_until_thread_exit(dir.clone());
    resolute::storage::Layout::at(dir)
}

#[test]
fn a_spilled_message_reaches_a_watcher_with_its_text_rather_than_empty() {
    let layout = a_layout("spill");
    let mut log = resolute::events::log::EventLog::open(
        &layout,
        "s-spill",
        resolute::storage::perms::Policy::default(),
        resolute::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
    )
    .expect("a log");

    let long = "w".repeat(200_000);
    let mut payload = serde_json::Map::new();
    payload.insert("content".into(), serde_json::Value::from(long.clone()));
    payload.insert("storage".into(), serde_json::Value::from("inline"));
    let written = log
        .append(resolute::events::Event::new(
            0,
            "2020-01-01T00:00:00Z",
            "s-spill".to_string(),
            "user_msg",
            payload,
        ))
        .expect("the log takes it");

    assert_eq!(
        written.payload.get("storage").and_then(|v| v.as_str()),
        Some("spilled"),
        "the message was not large enough to be written beside the log, so this \
         measures nothing. The threshold moved."
    );
    assert_eq!(
        written.payload.get("content").and_then(|v| v.as_str()),
        Some(""),
        "the written event still carries the text, so there is nothing to restore"
    );

    let restored = log.restored(&written);
    assert_eq!(
        restored.payload.get("content").and_then(|v| v.as_str()),
        Some(long.as_str()),
        "a watcher is handed an empty message where the operator wrote 200,000 \
         characters, and nothing tells it the text is elsewhere"
    );
    let on_disk = reads::must_read(&layout.session_events("s-spill"));
    assert!(
        on_disk.contains("\"storage\":\"spilled\""),
        "the log stopped writing the message beside itself, so this measures nothing"
    );
    assert!(
        !on_disk.contains(&long),
        "restoring the text for a watcher wrote it back into the log, so the file the \
         log keeps small is the size of everything that ever passed through it"
    );
}

#[test]
fn the_watcher_a_session_hands_events_to_is_handed_the_restored_one() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let live = reads::must_read(&root.join("src/session/live.rs"));
    let at = live
        .find("observer(")
        .expect("a session hands its events to a watcher somewhere");
    let call: String = live[at..].chars().take(60).collect();
    assert!(
        call.contains("restored"),
        "a session hands its watcher the event as the log wrote it, so every message \
         large enough to be stored beside the log reaches a watching client empty. \
         The call reads: {call}"
    );
}

#[test]
fn a_message_whose_stored_text_cannot_be_read_says_so_rather_than_reading_as_empty() {
    let layout = a_layout("missing");
    let mut log = resolute::events::log::EventLog::open(
        &layout,
        "s-missing",
        resolute::storage::perms::Policy::default(),
        resolute::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
    )
    .expect("a log");

    let long = "w".repeat(200_000);
    let mut payload = serde_json::Map::new();
    payload.insert("content".into(), serde_json::Value::from(long));
    payload.insert("storage".into(), serde_json::Value::from("inline"));
    let written = log
        .append(resolute::events::Event::new(
            0,
            "2020-01-01T00:00:00Z",
            "s-missing".to_string(),
            "user_msg",
            payload,
        ))
        .expect("the log takes it");

    let hash = written
        .payload
        .get("blob_hash")
        .and_then(|v| v.as_str())
        .expect("a name for the file beside the log")
        .to_string();
    let mut removed = false;
    for candidate in [
        layout.root().join("cache").join(&hash),
        layout.root().join("blobs").join(&hash),
    ] {
        if std::fs::remove_file(&candidate).is_ok() {
            removed = true;
        }
    }
    if !removed {
        let found = walk_for(layout.root(), &hash);
        let path = found.unwrap_or_else(|| {
            panic!(
                "the file the log wrote beside it is nowhere under {}",
                layout.root().display()
            )
        });
        std::fs::remove_file(&path).expect("the file is removed");
    }

    let restored = log.restored(&written);
    let said = restored
        .payload
        .get("content")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    assert!(
        !said.is_empty(),
        "a message whose stored text has gone is handed to a watcher as an empty \
         string, which reads as a message the operator never wrote rather than as \
         one that could not be read"
    );
    assert!(
        said.contains("cannot be read") || said.contains("cannot be read back"),
        "the watcher is told nothing about why the message is missing: {said}"
    );
}

fn walk_for(dir: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = walk_for(&path, name) {
                return Some(found);
            }
        } else if path.file_name().is_some_and(|found| found == name) {
            return Some(path);
        }
    }
    None
}

#[test]
fn one_rule_decides_a_mode_change_and_both_callers_ask_it() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let provider = reads::must_read(&root.join("src/mcp/provider.rs"));
    assert!(
        provider.contains("modeswitch::switch_mode"),
        "the MCP server decides a mode change on its own, so the dashboard and a \
         connected tool can disagree about what activating a mode does"
    );
    let conn = reads::must_read(&root.join("src/daemon/conn.rs"));
    assert!(
        conn.contains("modeswitch::switch_mode"),
        "the socket decides a mode change on its own"
    );
    assert!(
        !provider.contains("format!(\"/mode {mode}\")"),
        "the MCP server writes the slash command itself, so there are two \
         places that decide what activating a mode sends"
    );
}

#[test]
fn a_mode_change_asks_for_a_session_the_daemon_is_running() {
    let layout = a_layout("modes");
    let registry = resolute::daemon::registry::Registry::new(
        layout.root().to_path_buf(),
        resolute::daemon::perm::Broker::new(),
    );
    let refusal = modeswitch::switch_mode_from(&registry, &layout, "s-nothing", "Deep Reasoning", true, "operator")
        .expect_err("a session that is not running is refused");
    assert!(
        refusal.is_the_callers_fault(),
        "asking about a session nobody started is reported as the daemon's own fault"
    );
    assert!(
        refusal.message().contains("s-nothing"),
        "the refusal does not name the session it could not find: {}",
        refusal.message()
    );
}

#[test]
fn the_modes_a_daemon_offers_are_the_modes_it_has_installed() {
    let layout = a_layout("installed");
    let offered = modeswitch::installed(&layout);
    let rows = offered.as_array().expect("a list of modes");
    assert!(
        !rows.is_empty(),
        "no mode is installed, so the list offered to a chooser was never checked"
    );
    for row in rows {
        assert!(
            row.get("name").and_then(|v| v.as_str()).is_some(),
            "a mode is offered to a chooser with no name to choose it by: {row}"
        );
    }
    let names: Vec<&str> = rows
        .iter()
        .filter_map(|row| row.get("name").and_then(|v| v.as_str()))
        .collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(
        sorted.len(),
        names.len(),
        "two modes answer to one name, so choosing one of them is a coin toss: {names:?}"
    );
}

#[test]
fn the_page_reaches_a_mode_over_the_socket_the_command_line_speaks() {
    use resolute::daemon::protocol::ClientMessage;

    let asked = ClientMessage::ModeSet {
        session_id: "s-1".to_string(),
        mode: "Deep Reasoning".to_string(),
        activate: true,
    };
    let line = asked.to_json().to_string();
    let read_back = ClientMessage::parse(&line).expect("the daemon reads what the page writes");
    assert!(
        matches!(
            read_back,
            ClientMessage::ModeSet { ref mode, activate: true, .. } if mode == "Deep Reasoning"
        ),
        "a mode chosen by name does not survive the wire"
    );

    let listing = ClientMessage::Modes {
        session_id: String::new(),
    };
    let read_back = ClientMessage::parse(&listing.to_json().to_string())
        .expect("a listing with no session is a listing of what is installed");
    assert!(matches!(read_back, ClientMessage::Modes { .. }));
}

fn the_compiled_page() -> String {
    let bundle =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/dashboard/assets/index.js");
    reads::must_read(&bundle)
}

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn front_end_source() -> Vec<(String, String)> {
    let root = repository_root().join("dashboard/src");
    let mut out = Vec::new();
    gather(&root, &mut out);
    assert!(
        out.len() > 20,
        "the walk found {} front-end source file(s), which cannot be right",
        out.len()
    );
    out
}

fn gather(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            gather(&path, out);
            continue;
        }
        let named = path.to_string_lossy().to_string();
        if named.ends_with(".ts") || named.ends_with(".tsx") {
            out.push((named, reads::must_read(&path)));
        }
    }
}

fn types_the_page_sends() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (named, body) in front_end_source() {
        let mut rest = body.as_str();
        while let Some(at) = rest.find("type: '") {
            let tail = &rest[at + "type: '".len()..];
            let Some(end) = tail.find('\'') else { break };
            out.push((named.clone(), tail[..end].to_string()));
            rest = &tail[end..];
        }
    }
    out.sort();
    out.dedup();
    out
}

#[test]
fn every_message_the_page_sends_is_one_the_daemon_reads() {
    use resolute::daemon::protocol::ClientMessage;

    let named = types_the_page_sends();
    assert!(
        named.iter().any(|(_, kind)| kind == "input"),
        "the front end names no message at all, so the read found nothing and this \
         proves nothing: {named:?}"
    );

    let unknown = |kind: &str| {
        ClientMessage::parse(&serde_json::json!({ "type": kind }).to_string())
            .err()
            .is_some_and(|why| why.contains("is not a message type"))
    };

    assert!(
        unknown("a-message-the-daemon-has-never-heard-of"),
        "the daemon accepts a message type nobody declared, so this walk cannot tell \
         a real message from an invented one"
    );

    for (file, kind) in &named {
        assert!(
            !unknown(kind),
            "{file} sends `{kind}` and the daemon has no such message, so that control \
             answers with a refusal an operator cannot act on"
        );
    }
}

#[test]
fn no_mode_is_a_name_no_installed_mode_answers_to() {
    let layout = a_layout("standard");
    let offered = modeswitch::installed(&layout);
    let rows = offered.as_array().expect("a list of modes");
    assert!(
        !rows.is_empty(),
        "no mode is installed, so the list offered to a chooser was never checked"
    );
    for row in rows {
        assert_ne!(
            row.get("name").and_then(|v| v.as_str()),
            Some("Standard"),
            "a mode is installed under the name the selector uses for having no mode \
             active, so choosing it is ambiguous: it either turns that mode on or \
             turns everything off, and the two cannot both be right"
        );
    }
    let script = the_compiled_page();
    assert!(
        script.contains("Standard"),
        "the page no longer carries the name it shows for having no mode active, so \
         this comparison is against nothing"
    );
}

#[test]
fn the_state_the_indicator_watches_is_a_state_the_daemon_reports() {
    let running = resolute::session::state::State::Running;
    assert_eq!(
        running.as_str(),
        "running",
        "the name the daemon broadcasts for a session that is working has changed, and \
         the page still watches for the old one, so the indicator never starts"
    );

    let source = reads::must_read(&repository_root().join("dashboard/src/components/Canvas.tsx"));
    assert!(
        source.contains(&format!("'{}'", running.as_str())),
        "the page watches for a state the daemon never sends"
    );

    let mut settled = 0;
    for state in resolute::session::state::ALL_STATES {
        if state == running {
            continue;
        }
        assert_ne!(
            state.as_str(),
            running.as_str(),
            "two states answer to one name"
        );
        settled += 1;
    }
    assert!(
        settled >= 8,
        "the walk read {settled} states other than the working one, which cannot be \
         right"
    );
}

#[test]
fn a_turn_that_pauses_for_a_tool_does_not_leave_the_session_reporting_it_is_idle() {
    use resolute::session::state::State;
    for during in [State::Running, State::WaitingPermission] {
        assert!(
            !during.is_terminal(),
            "{} is treated as the end of a session, so a turn that reaches it would \
             stop the indicator and stop the page listening",
            during.as_str()
        );
    }
    assert!(
        State::WaitingUserInput.as_str() != State::Running.as_str(),
        "a session waiting for its operator reports the same state as one that is \
         working, so nothing can tell a finished turn from a running one"
    );
}

#[test]
fn one_rule_reads_a_run_and_the_tool_server_is_the_only_caller_that_asks_it() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let provider = reads::must_read(&root.join("src/mcp/provider.rs"));
    assert!(
        provider.contains("chronicle::read::run"),
        "the tool server assembles a run on its own, so what it reports and what the \
         dashboard reports can differ for the same log"
    );
    let conn = reads::must_read(&root.join("src/daemon/conn.rs"));
    let protocol = reads::must_read(&root.join("src/daemon/protocol.rs"));
    assert!(
        !conn.contains("chronicle::read::run") && !protocol.contains("\"chronicle.run\" =>"),
        "the page socket reads a run again, which no page asks for since the full Chronicle page reads steps; a second caller is a second answer to keep in step"
    );
    assert!(
        conn.contains("chronicle::steps::steps(") && protocol.contains("\"chronicle.steps\" =>"),
        "the control failed: the page socket does not read the steps the full Chronicle page asks for"
    );
    assert!(
        !provider.contains("assemble_run"),
        "the tool server still assembles the run itself, so there are two answers to \
         what a run is"
    );
    assert_eq!(
        provider.matches("chronicle::read::unreadable_log").count()
            + provider.matches("fn unreadable_log").count(),
        provider.matches("unreadable_log").count(),
        "there is a second copy of the sentence a caller is told when a log cannot be \
         read"
    );
}

#[test]
fn a_run_read_from_a_log_carries_its_turns_and_the_chains_verdict() {
    let layout = a_layout("chronicle");
    let mut log = resolute::events::log::EventLog::open(
        &layout,
        "s-chron",
        resolute::storage::perms::Policy::default(),
        resolute::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
    )
    .expect("a log");

    let payload = |value: serde_json::Value| value.as_object().cloned().unwrap();
    log.append(resolute::events::Event::new(
        0,
        "2020-01-01T00:00:00Z",
        "s-chron",
        "user_msg",
        payload(serde_json::json!({ "content": "do the thing", "storage": "inline" })),
    ))
    .expect("a message");

    let project = layout.root().join("project");
    std::fs::create_dir_all(&project).unwrap();
    resolute::session::Meta {
            session_id: "s-chron".into(), state: resolute::session::State::Completed,
            project_path: project.canonicalize().unwrap().display().to_string(), model_id: "fixture".into(),
            parent_session: None, last_seq: 0, log_version: resolute::session::SESSION_LOG_VERSION,
            min_reader: resolute::session::SESSION_LOG_VERSION,
        }.write(&layout, resolute::storage::perms::Policy::default()).unwrap();
    let document = resolute::chronicle::read::run(&layout, "s-chron", 0, 100)
        .unwrap_or_else(|refusal| panic!("{}", refusal.message()));
    assert_eq!(document["session"], "s-chron");
    assert!(
        document["turns"]
            .as_array()
            .is_some_and(|held| !held.is_empty()),
        "a log with a message in it assembled no turn at all: {document}"
    );
    assert!(
        document.get("chain").is_some(),
        "a run is handed to a reader with nothing said about whether the log holds \
         together: {document}"
    );
}

#[test]
fn a_run_for_a_session_that_never_existed_is_the_callers_mistake() {
    let layout = a_layout("chronicle-missing");
    let refusal = resolute::chronicle::read::run(&layout, "s-nothing", 0, 100)
        .expect_err("a session with no log is refused");
    assert!(
        refusal.is_the_callers_fault(),
        "asking about a log that was never written is reported as the daemon's own \
         fault, so an operator is told to look for a problem that is not there"
    );
    assert!(
        refusal.message().contains("s-nothing"),
        "the refusal does not name the session it could not find: {}",
        refusal.message()
    );
}

#[test]
fn how_much_of_a_log_a_reader_asks_for_is_decided_in_one_place() {
    use resolute::chronicle::read::{EVENTS_BY_DEFAULT, MOST_EVENTS, asked_for};

    assert_eq!(asked_for(None, None), (0, EVENTS_BY_DEFAULT as usize));
    assert_eq!(asked_for(Some(12), Some(5)), (12, 5));
    assert_eq!(
        asked_for(None, Some(0)),
        (0, 1),
        "a reader asking for nothing is given nothing, and then reads an empty run as \
         a session that did nothing"
    );
    assert_eq!(
        asked_for(None, Some(MOST_EVENTS * 10)),
        (0, MOST_EVENTS as usize),
        "a reader can ask for a log large enough to hold the daemon's memory open"
    );
}

#[test]
fn a_plugin_the_daemon_refused_to_load_is_reported_with_the_reason() {
    let layout = a_layout("plugins");
    let broken = resolute::plugin::install::Discovered {
        dir: layout.root().join("plugins").join("halfwritten"),
        outcome: Err("its manifest names no command to run".to_string()),
        confinement: resolute::plugin::install::Confinement::Unconfined,
        enabled: true,
    };
    let row = resolute::plugin::report::row(&broken);
    assert_eq!(
        row["loaded"], false,
        "a plugin the daemon could not load is reported as loaded: {row}"
    );
    assert_eq!(
        row["why_not"], "its manifest names no command to run",
        "a plugin the daemon refused is listed with nothing said about why, so the \
         operator sees a name and no way to act on it: {row}"
    );
    assert_eq!(
        row["name"], "halfwritten",
        "a plugin whose manifest could not be read is listed under no name at all"
    );
    assert!(
        row["tools"].as_array().is_some_and(|held| held.is_empty()),
        "a plugin that did not load is reported as offering tools: {row}"
    );
}

#[test]
fn the_confinement_a_plugin_runs_under_is_reported_rather_than_assumed() {
    let layout = a_layout("plugins-confinement");
    for confinement in [
        resolute::plugin::install::Confinement::Confined,
        resolute::plugin::install::Confinement::Unconfined,
    ] {
        let plugin = resolute::plugin::install::Discovered {
            dir: layout.root().join("plugins").join("probe"),
            outcome: Err("not read".to_string()),
            confinement,
            enabled: false,
        };
        let row = resolute::plugin::report::row(&plugin);
        assert_eq!(
            row["confinement"],
            confinement.as_str(),
            "a plugin is reported under a confinement it does not run in: {row}"
        );
        assert_eq!(
            row["enabled"], false,
            "a plugin nobody enabled is reported as enabled: {row}"
        );
    }
}

#[test]
fn a_daemon_with_no_plugin_directory_reports_none_rather_than_refusing() {
    let layout = a_layout("plugins-empty");
    let listed = resolute::plugin::report::installed_or_refused(&layout, None, env!("CARGO_PKG_VERSION"))
        .expect("a home with no plugin directory is not refused");
    assert!(
        listed.as_array().is_some_and(|held| held.is_empty()),
        "a home with no plugins in it did not report an empty list: {listed}"
    );
}

#[test]
fn a_refusal_says_whose_mistake_it_was_in_one_place() {
    use resolute::refusal::Refusal;

    let theirs = Refusal::of_the_caller("you asked about a session nobody started");
    assert!(theirs.is_the_callers_fault());
    assert_eq!(theirs.message(), "you asked about a session nobody started");

    let ours = Refusal::of_the_daemon("the daemon could not read its own log");
    assert!(
        !ours.is_the_callers_fault(),
        "a fault the daemon owns is reported as the caller's, so an operator is sent \
         looking for a mistake they did not make"
    );

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    for named in ["src/daemon/modeswitch.rs", "src/chronicle/read.rs"] {
        let source = reads::must_read(&root.join(named));
        assert!(
            source.contains("use crate::refusal::Refusal;"),
            "{named} carries its own idea of whose mistake a refusal was, so two \
             surfaces can disagree about whether an operator should look for a \
             problem on their side"
        );
        assert!(
            !source.contains("pub enum Refusal"),
            "{named} still declares a refusal of its own"
        );
    }
}

fn effects_that_relist(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    for chunk in source.split("useEffect(").skip(1) {
        let Some(at) = chunk.find("}, [") else {
            continue;
        };
        let body = &chunk[..at];
        if !body.contains("relist(") {
            continue;
        }
        let deps = &chunk[at + "}, [".len()..];
        let Some(end) = deps.find("])") else {
            continue;
        };
        out.push(deps[..end].to_string());
    }
    out
}

#[test]
fn the_session_list_is_read_again_when_the_page_opens_a_different_session() {
    let rail = repository_root().join("dashboard/src/components/Rail.tsx");
    let source = reads::must_read(&rail);

    let found = effects_that_relist(&source);
    assert_eq!(
        found.len(),
        1,
        "one effect reads the rail's session list and this walk found {}. At none the \
         list is never read; at more than one they can disagree about what the rail \
         shows",
        found.len()
    );

    let deps = &found[0];
    for named in ["connection", "session"] {
        assert!(
            deps.split(',').any(|held| held.trim() == named),
            "the rail reads its session list again on {deps} and not on `{named}`. A \
             session started from the page carries a new `session`, so a list that \
             does not follow it leaves that session out of the rail and offers the \
             menu of a session that is not running"
        );
    }
}

#[test]
fn control_the_walk_reads_the_dependencies_of_the_effect_that_lists() {
    let one = "useEffect(() => {\n  relist()\n  }, [connection, relist, session])";
    assert_eq!(
        effects_that_relist(one),
        vec!["connection, relist, session"]
    );

    let elsewhere = "useEffect(() => {\n  focus()\n  }, [searching])";
    assert!(
        effects_that_relist(elsewhere).is_empty(),
        "the walk reports an effect that never lists, so what it reports cannot be \
         acted on"
    );

    let two = "useEffect(() => { relist() }, [a])useEffect(() => { relist() }, [b])";
    assert_eq!(effects_that_relist(two).len(), 2);
}

struct Sent {
    wire: &'static str,
    why: &'static str,
}

const fn sent(wire: &'static str, why: &'static str) -> Sent {
    Sent { wire, why }
}

const THE_DAEMON_SENDS: &[Sent] = &[
    sent(
        "attached",
        "the page opens its stream and reads the session it was given from the reply \
         to its own request, so it has the answer before this arrives",
    ),
    sent("event", "Canvas.tsx renders the turns a session records"),
    sent(
        "output",
        "raw terminal bytes for a client drawing a screen; the page renders events \
         instead and has no screen to write them to",
    ),
    sent(
        "terminal.preamble",
        "terminal setup for a rendered client that reports a terminal; the page renders \
         events and has no terminal screen to initialize",
    ),
    sent("closed", "Canvas.tsx says why a session ended"),
    sent(
        "device.seen",
        "NewNetworkAlert.tsx tells every other page that a paired device signed in from a \
         network it was not seen on before, with Lock down beside it",
    ),
    sent(
        "backup.notice",
        "BackupNoticeBanner.tsx says on every page that a scheduled backup was skipped, and why",
    ),
    sent(
        "update.available",
        "UpdateAlert.tsx asks whether to install the newer release, and Yes sends update.install",
    ),
    sent(
        "perm.request",
        "App.tsx holds the outstanding request by session and Canvas.tsx puts it to \
         the operator",
    ),
    sent(
        "perm.resolved",
        "App.tsx drops the request once it is answered",
    ),
    sent(
        "reminder",
        "App.tsx holds what is due and ReminderAsk.tsx puts it to the operator",
    ),
    sent("state", "Canvas.tsx starts and stops the indicator"),
    sent(
        "session.changed",
        "ModeSelect.tsx re-reads the modes of the session it names",
    ),
    sent(
        "sessions.changed",
        "Rail.tsx and Projects.tsx list the sessions again",
    ),
    sent(
        "project.changed",
        "ProjectPage.tsx reads the board again when the project it names is the one on screen",
    ),
    sent(
        "store.changed",
        "changes.ts tells Library, Automations, Schedule, Notes and NoteBrowser that \
         their store changed, and Plugins that the plugin directory changed, and each \
         reads it again",
    ),
    sent(
        "settings.changed",
        "changes.ts tells SettingsPanel, ModelSelect, SettingsModels, DeployMenu, \
         AutomationEditor and Plugins, and each reads its settings again; SettingsPanel \
         only when nothing on screen is unsaved",
    ),
    sent(
        "daemon.restart",
        "App.tsx hands it to SettingsFields.ts, whose RestartNotice says beside each saved \
         field whether the daemon restarts in a few seconds, waits for a named turn or is \
         restarting; on restarting the connection light says Restarting and the page signs \
         in again with short waits",
    ),
    sent(
        "reply",
        "daemon.ts reads the answer to a request the page made",
    ),
    sent("error", "Canvas.tsx and daemon.ts both surface a refusal"),
    sent(
        "said",
        "Canvas.tsx draws what the session's screen said, as a notice, in order with \
         the events around it",
    ),
    sent(
        "notice",
        "Canvas.tsx draws a notice that carries its session_id in that session's \
         conversation, and DaemonNoticeBanner.tsx shows one without a session_id, which \
         is about the daemon; cli/client.rs prints both",
    ),
    sent(
        "text.delta",
        "Canvas.tsx draws the streamed words as one provisional answer, withdrawn on \
         reset and replaced by the recorded model_turn",
    ),
];

fn wire_names_of_server_messages() -> Vec<String> {
    let source = reads::must_read(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/daemon/protocol.rs"),
    );
    let at = source
        .find("impl ServerMessage {")
        .expect("the messages the daemon sends are written out in one place");
    let rest = &source[at..];
    let end = rest.find("\n}\n").unwrap_or(rest.len());
    let mut out = Vec::new();
    for piece in rest[..end].split("\"type\": \"").skip(1) {
        if let Some(name) = piece.split('"').next() {
            let name = name.to_string();
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

#[test]
fn every_message_the_daemon_sends_is_one_the_page_answers_for() {
    let sent = wire_names_of_server_messages();

    let mut unaccounted: Vec<String> = Vec::new();
    for name in &sent {
        if !THE_DAEMON_SENDS.iter().any(|held| held.wire == name) {
            unaccounted.push(name.clone());
        }
    }
    assert!(
        unaccounted.is_empty(),
        "the daemon sends these and nothing says what the page does with them. A \
         message the page drops is a thing the daemon did that the operator is never \
         told about. Add a row naming the file that handles it, or why the page has \
         nothing to do with it:\n  {}",
        unaccounted.join("\n  ")
    );

    let mut stale: Vec<String> = Vec::new();
    for held in THE_DAEMON_SENDS {
        if !sent.iter().any(|name| name == held.wire) {
            stale.push(format!("{}: {}", held.wire, held.why));
        }
    }
    assert!(
        stale.is_empty(),
        "these rows account for messages the daemon does not send:\n  {}",
        stale.join("\n  ")
    );

    let page = front_end_source();
    for held in THE_DAEMON_SENDS {
        if !held.why.contains(".tsx") && !held.why.contains(".ts") {
            continue;
        }
        let named = format!("'{}'", held.wire);
        assert!(
            page.iter().any(|(_, source)| source.contains(&named)),
            "`{}` is accounted for by a file that reads it and no front-end file \
             names it",
            held.wire
        );
    }
}

#[test]
fn the_answers_the_page_offers_are_the_answers_the_daemon_takes() {
    let source =
        reads::must_read(&repository_root().join("dashboard/src/components/PermissionAsk.tsx"));
    for answer in [
        resolute::daemon::protocol::Answer::Once,
        resolute::daemon::protocol::Answer::Deny,
        resolute::daemon::protocol::Answer::Session,
        resolute::daemon::protocol::Answer::Folder,
        resolute::daemon::protocol::Answer::Always,
    ] {
        let named = format!("'{}'", answer.as_str());
        assert!(
            source.contains(&named),
            "the daemon takes `{}` and the page does not offer it, so an operator \
             cannot give one of the answers a request expects",
            answer.as_str()
        );
    }

    let offered: Vec<&str> = source
        .split("{ id: '")
        .skip(1)
        .filter_map(|rest| rest.split_once('\'').map(|(id, _)| id))
        .collect();
    assert_eq!(
        offered.len(),
        source.matches("label: '").count(),
        "an answer on the page has a label and no id the daemon could read"
    );
    assert!(offered.len() >= 5, "the page's answer lists were not found: {offered:?}");
    for id in &offered {
        assert!(
            resolute::daemon::protocol::Answer::parse(id).is_some(),
            "the page offers `{id}`, a word the daemon refuses"
        );
    }
}

#[test]
fn the_request_the_page_puts_to_the_operator_is_the_one_the_daemon_composed() {
    let ask =
        reads::must_read(&repository_root().join("dashboard/src/components/PermissionAsk.tsx"));
    assert!(
        ask.contains("ask.facts.map"),
        "the page writes its own account of what is being asked for instead of \
         rendering the lines the daemon composed, so the two surfaces can describe \
         one request differently"
    );

    let composed = reads::must_read(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/cli/ui/permission.rs"),
    );
    assert!(
        composed.contains("pub fn facts(&self)"),
        "nothing composes the lines a request is described by"
    );

    let turn = reads::must_read(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/session/turn.rs"),
    );
    assert!(
        turn.contains("facts: prompt.facts()"),
        "the request the daemon sends carries lines from somewhere other than the one \
         place that composes them"
    );

    let app = reads::must_read(&repository_root().join("dashboard/src/App.tsx"))
        + &reads::must_read(&repository_root().join("dashboard/src/askFrames.ts"));
    assert!(app.contains("askOf(message)"), "the page does not read a request through the one function that keeps every field");
    for field in ["call_id", "tool", "grant_scope", "facts"] {
        assert!(
            app.contains(&format!("message.{field}")),
            "the page drops `{field}` from a request, so the operator answers with \
             less than the daemon told them"
        );
    }
}

#[test]
fn the_class_a_tool_call_is_shown_under_is_the_class_the_daemon_recorded() {
    let mut declared: Vec<String> = crate_action_classes()
        .into_iter()
        .map(str::to_string)
        .collect();
    let source = reads::must_read(&repository_root().join("dashboard/src/components/ToolCall.tsx"));

    let mut offered = keys_of(&source, "CLASSES");
    declared.sort();
    offered.sort();
    assert_eq!(
        offered, declared,
        "the classes the page shows a tool call under and the classes the daemon \
         records on one are different lists, so a call is shown under a name of the \
         browser's own or a name nothing is ever recorded under"
    );

    let canvas = reads::must_read(&repository_root().join("dashboard/src/components/Canvas.tsx"));
    assert!(
        canvas.contains("event.action_class"),
        "the conversation works out for itself what kind of thing a tool call was \
         rather than reading the class the daemon put on the event"
    );
    for named in ["case 'tool_call'", "case 'tool_result'"] {
        assert!(
            canvas.contains(named),
            "the conversation drops `{named}`, so an operator watching a session is \
             shown their own message and the reply and nothing the agent did in \
             between"
        );
    }
}

fn crate_action_classes() -> Vec<&'static str> {
    resolute::events::ALL_ACTION_CLASSES
        .iter()
        .map(|class| class.as_str())
        .collect()
}

fn keys_of(source: &str, named: &str) -> Vec<String> {
    let at = source
        .find(named)
        .unwrap_or_else(|| panic!("`{named}` is the list this walk reads"));
    let rest = &source[at..];
    let opened = rest
        .find("= {")
        .unwrap_or_else(|| panic!("`{named}` is written out with its entries"));
    let body = &rest[opened + "= {".len()..];
    let mut depth = 0usize;
    let mut out = Vec::new();
    for line in body.lines() {
        let trimmed = line.trim();
        if depth == 0 && trimmed == "}" {
            break;
        }
        if depth == 0
            && let Some((key, _)) = trimmed.split_once(':')
            && key
                .chars()
                .all(|held| held.is_ascii_alphanumeric() || held == '_')
            && !key.is_empty()
        {
            out.push(key.to_string());
        }
        depth += trimmed.matches('{').count();
        depth = depth.saturating_sub(trimmed.matches('}').count());
    }
    out
}

#[test]
fn control_the_walk_reads_the_keys_of_a_list_and_not_the_keys_inside_one() {
    let one = "const CLASSES: Record<X, Y> = {\n  read: { label: 'Read' },\n  write: { label: 'W' },\n}\n";
    assert_eq!(keys_of(one, "CLASSES"), vec!["read", "write"]);
    assert!(
        keys_of("const CLASSES: Record<X, Y> = {\n}\n", "CLASSES").is_empty(),
        "the walk reports an entry where the list has none, so what it reports cannot \
         be acted on"
    );
}

#[test]
fn what_the_manual_says_the_page_does_with_a_request_is_what_it_does() {
    let manual =
        reads::must_read(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/manual.md"));
    let said = "A permission request reaches the page and is answered there.";
    let undone = "answered once or not at all";
    assert!(
        manual.contains(said),
        "the manual's account of the dashboard does not tell an operator that a \
         request can be answered there, so they are left believing they have to be \
         at the terminal"
    );
    assert!(
        manual.contains(undone),
        "the manual's account of the dashboard does not tell an operator that a \
         command which cannot be undone is answered differently there"
    );

    let ask =
        reads::must_read(&repository_root().join("dashboard/src/components/PermissionAsk.tsx"));
    for label in ["Allow once", "Allow for this session", "Deny"] {
        assert!(
            ask.contains(&format!("label: '{label}'")),
            "the manual names `{label}` as one of the three answers and the page does \
             not offer it"
        );
    }

    let app = reads::must_read(&repository_root().join("dashboard/src/App.tsx"));
    assert!(
        app.contains("'perm.request'"),
        "the manual says a request reaches the page and nothing on the page reads one"
    );

    let canvas = reads::must_read(&repository_root().join("dashboard/src/components/Canvas.tsx"));
    let decide = reads::must_read(&repository_root().join("dashboard/src/components/decideAsk.ts"));
    assert!(
        decide.contains("'perm.decide'") && canvas.contains("decideAsk"),
        "the manual says a request is answered on the page and nothing on the page \
         sends an answer"
    );
}

#[test]
fn a_command_that_cannot_be_undone_is_answered_the_same_way_on_either_surface() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let turn = reads::must_read(&root.join("src/session/turn.rs"));
    assert!(
        turn.contains("confirm_route(screen, session, grants, call, &prompt, cwd)"),
        "a command that cannot be undone is put to the screen whatever is driving \
         the session, and a page has no keyboard to answer it with, so the session \
         waits for a key nobody can send"
    );
    assert_eq!(
        turn.matches("screen.ask_type_back(").count(),
        1,
        "more than one place asks for the phrase, so one of them can stop routing"
    );

    let broker = reads::must_read(&root.join("src/daemon/perm.rs"));
    assert!(
        broker.contains("&& !verified"),
        "the daemon broker accepted destructive approval without verified user-password authentication"
    );

    let ask =
        reads::must_read(&repository_root().join("dashboard/src/components/PermissionAsk.tsx"));
    assert!(
        ask.contains("ask.confirm"),
        "the page offers one shape of answer for every request, so a command that \
         cannot be undone is one click like any other"
    );
    let asked_for = ask
        .split_once("export const CONFIRM_PHRASE = '")
        .and_then(|(_, rest)| rest.split_once('\''))
        .map(|(phrase, _)| phrase.to_string())
        .expect("the page names the phrase it asks an operator to type");
    assert!(
        resolute::sandbox::catastrophic::type_back_accepted(&asked_for),
        "the page asks an operator to type `{asked_for}` and the daemon does not \
         accept it, so the answer is refused however carefully it is typed"
    );
    assert!(
        ask.contains("ask.needsUserPassword ?") && ask.contains("USER_PASSWORD_RUNS_IT"),
        "the page asks the user password on a question the daemon did not mark as needing it, \
         so a confirm the terminal answers with its phrase is answered differently on the page"
    );
}
