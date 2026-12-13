#[path = "common/mod.rs"]
mod common;

use common::Fixture;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};

const TOKEN: &str = "5555555:AAHtestdeploytoken";
const BOT: &str = "resolute_deploy_bot";
const CHAT: &str = "9182736455";

struct FakeTelegram {
    port: u16,
    sent: Arc<Mutex<Vec<Value>>>,
    status: Arc<AtomicU16>,
}

impl FakeTelegram {
    fn start() -> FakeTelegram {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a port to listen on");
        let port = listener.local_addr().expect("a bound address").port();
        let sent = Arc::new(Mutex::new(Vec::new()));
        let status = Arc::new(AtomicU16::new(200));
        let sent_for_thread = Arc::clone(&sent);
        let status_for_thread = Arc::clone(&status);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let Some((line, body)) = read_request(&mut stream) else {
                    continue;
                };
                let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                let code = status_for_thread.load(Ordering::SeqCst);
                let reply = if line.contains("/sendMessage") {
                    sent_for_thread.lock().unwrap().push(parsed);
                    json!({"ok": code == 200, "result": {"message_id": 1}})
                } else if line.contains("/getMe") {
                    json!({"ok": true, "result": {"id": 1, "username": BOT}})
                } else {
                    json!({"ok": true, "result": []})
                };
                let payload = reply.to_string();
                let head = format!(
                    "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(payload.as_bytes());
                let _ = stream.flush();
            }
        });
        FakeTelegram { port, sent, status }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn sent(&self) -> Vec<Value> {
        self.sent.lock().unwrap().clone()
    }

    fn refuse_with(&self, code: u16) {
        self.status.store(code, Ordering::SeqCst);
    }
}

fn read_request(stream: &mut std::net::TcpStream) -> Option<(String, String)> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 2048];
    loop {
        let read = loop { match stream.read(&mut chunk) { Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue, other => break other.ok()? } };
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        let text = String::from_utf8_lossy(&buffer).to_string();
        if let Some(split) = text.find("\r\n\r\n") {
            let head = text[..split].to_string();
            let length = head
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            let mut body = text[split + 4..].to_string();
            while body.len() < length {
                let read = loop { match stream.read(&mut chunk) { Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue, other => break other.ok()? } };
                if read == 0 {
                    break;
                }
                body.push_str(&String::from_utf8_lossy(&chunk[..read]));
            }
            let line = head.lines().next().unwrap_or_default().to_string();
            return Some((line, body));
        }
    }
    None
}

fn layout_of(fixture: &Fixture) -> resolute::storage::Layout {
    resolute::storage::Layout::at(fixture.home())
}

fn a_session_that_said(fixture: &Fixture, id: &str, asked: &str, answered: &str) {
    let layout = layout_of(fixture);
    let policy = resolute::storage::perms::Policy::default();
    let mut log = resolute::events::log::EventLog::open(
        &layout,
        id,
        policy,
        resolute::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
    )
    .expect("a log to write");
    let cabinet = resolute::context::cabinet::Cabinet::open(
        &layout,
        resolute::context::cabinet::Which::General,
        policy,
    )
    .expect("a cabinet");
    log.set_cabinet(cabinet, layout.clone());

    let payload = |value: Value| value.as_object().cloned().expect("an object");
    for (stamp, kind, body) in [
        (
            "2020-01-01T00:00:00Z",
            "session_start",
            json!({
                "project_path": "/tmp/project",
                "model_id": "test/model",
                "pid": 1,
                "config_snapshot": {}
            }),
        ),
        (
            "2020-01-01T00:00:01Z",
            "user_msg",
            json!({ "content": asked }),
        ),
        (
            "2020-01-01T00:00:02Z",
            "model_turn",
            json!({
                "turn": 1,
                "content": answered,
                "tool_calls": [],
                "finish_reason": "stop",
                "tokens_in": 12,
                "tokens_out": 4,
                "latency_ms": 30
            }),
        ),
    ] {
        log.append(resolute::events::Event::new(
            0,
            stamp,
            id,
            kind,
            payload(body),
        ))
        .expect("the event to append");
    }
}

fn an_agent_on_telegram(fixture: &Fixture) {
    let dir = fixture.root.join("pkg-courier");
    std::fs::create_dir_all(&dir).expect("a package directory");
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"courier\"\nversion = \"1.0.0\"\n\
             summary = \"Carries a conversation to a chat\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"courier\"\n\
             persona = \"Courier hands a conversation on without changing it.\"\n\n\
             [runtime]\nmodel = \"test/model\"\n\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n\n\
             [platforms]\ntelegram = \"@{BOT}\"\n"
        ),
    )
    .expect("the manifest to write");
    assert!(
        fixture.cli(&["agent", "install", dir.to_str().unwrap()]).ok,
        "the agent did not install"
    );
}

fn config_reaching(telegram: &FakeTelegram, with_token: bool) -> String {
    let token = if with_token {
        format!("token = \"{TOKEN}\"\n")
    } else {
        String::new()
    };
    format!("[agent_runtime]\nmulti_agent = true\n\n{}", the_own_agents_config_reaching(telegram, &token))
}

fn the_own_agents_config_reaching(telegram: &FakeTelegram, token: &str) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\n\
         base_url = \"http://127.0.0.1:1\"\napi_key = \"test-key\"\n\n\
         [platforms.telegram]\n{token}api_base_url = \"{}\"\n",
        telegram.base_url()
    )
}

#[test]
fn with_multi_agent_off_a_sent_conversation_is_carried_on_by_the_install_own_agent() {
    let telegram = FakeTelegram::start();
    let fixture = Fixture::new("deploy-own-agent");
    fixture.write_config(&format!("[operator]\nagent_name = \"Spark\"\n\n{}", the_own_agents_config_reaching(&telegram, &format!("token = \"{TOKEN}\"\n"))));
    an_agent_on_telegram(&fixture);
    a_session_that_said(&fixture, "s_deploy09", "where does the log live", "under sessions");
    let held = loaded(&fixture);
    let answered = resolute::daemon::deploy::send_conversation(&layout_of(&fixture), Some(&held), "s_deploy09", "telegram", CHAT).expect("the conversation to send");
    assert_eq!(answered.get("continues_as").and_then(Value::as_str), Some("Spark"), "the reply does not name the install's own agent: {answered}");
    assert!(answered["continues"].as_str().unwrap_or_default().contains("Spark (the install's own agent) answers there"), "{answered}");
    let binding = binding_for(&fixture, resolute::daemon::platforms::THE_OWN_AGENT).expect("the conversation was not tied to the install's own agent, so a reply starts a new one");
    assert_eq!(binding.session, "s_deploy09");
    assert!(binding_for(&fixture, "courier").is_none(), "the conversation was bound to an installed agent that does not answer with multi-agent off");
}

fn loaded(fixture: &Fixture) -> resolute::config::Config {
    let paths = resolute::config::load::Paths {
        system_dir: fixture.root.join("no-system-config"),
        user_dir: fixture.home(),
        project_dir: fixture.project().join(".resolute"),
    };
    resolute::config::load(&paths).expect("the config to load")
}

fn binding_for(fixture: &Fixture, agent: &str) -> Option<resolute::agents::connector::Binding> {
    resolute::agents::index::binding_for(&layout_of(fixture), agent, "telegram", CHAT).unwrap()
}

#[test]
fn the_conversation_reaches_the_chat_and_the_session_follows_it() {
    let telegram = FakeTelegram::start();
    let fixture = Fixture::new("deploy-carries");
    fixture.write_config(&config_reaching(&telegram, true));
    an_agent_on_telegram(&fixture);
    a_session_that_said(
        &fixture,
        "s_deploy01",
        "where does the log live",
        "under sessions",
    );

    let held = loaded(&fixture);
    let answered = resolute::daemon::deploy::send_conversation(
        &layout_of(&fixture),
        Some(&held),
        "s_deploy01",
        "telegram",
        CHAT,
    )
    .expect("the conversation to send");

    let sent = telegram.sent();
    assert_eq!(sent.len(), 1, "the fake chat received {sent:?}");
    let text = sent[0]
        .get("text")
        .and_then(Value::as_str)
        .expect("the message carries text");
    assert!(
        text.contains("where does the log live") && text.contains("under sessions"),
        "the chat did not receive the conversation: {text}"
    );
    assert_eq!(
        sent[0].get("chat_id").and_then(Value::as_str),
        Some(CHAT),
        "the message went somewhere other than the destination: {sent:?}"
    );

    assert_eq!(
        answered.get("continues_as").and_then(Value::as_str),
        Some("courier"),
        "the reply does not say which agent carries on: {answered}"
    );

    let binding = binding_for(&fixture, "courier").expect(
        "no binding was written, so a reply in that chat starts a new conversation rather \
         than carrying on the one that was sent",
    );
    assert_eq!(binding.session, "s_deploy01");
    assert_eq!(binding.conversation.id, CHAT);
    assert_eq!(binding.conversation.platform, "telegram");
    assert!(
        !binding.session_ended,
        "a session with no end event was bound as ended, so it can never be resumed"
    );
}

#[test]
fn a_bound_session_is_the_one_a_reply_resumes() {
    let telegram = FakeTelegram::start();
    let fixture = Fixture::new("deploy-resumes");
    fixture.write_config(&config_reaching(&telegram, true));
    an_agent_on_telegram(&fixture);
    a_session_that_said(&fixture, "s_deploy02", "carry this on", "ready");

    let held = loaded(&fixture);
    resolute::daemon::deploy::send_conversation(
        &layout_of(&fixture),
        Some(&held),
        "s_deploy02",
        "telegram",
        CHAT,
    )
    .expect("the conversation to send");

    let binding = binding_for(&fixture, "courier").expect("a binding");
    let resumable = resolute::agents::connector::resumable(
        &binding,
        resolute::agents::wake::epoch_now(),
        resolute::agents::connector::DEFAULT_RESUME_TIMEOUT_HOURS,
    );
    assert_eq!(
        resumable,
        resolute::agents::platform::PriorSession::Active("s_deploy02".to_string()),
        "the binding was written and the resume path does not offer the session back"
    );
}

fn its_log_says_it_ended_and_its_meta_still_says_running(fixture: &Fixture, id: &str) {
    let layout = layout_of(fixture);
    let policy = resolute::storage::perms::Policy::default();
    let mut log = resolute::events::log::EventLog::open(
        &layout,
        id,
        policy,
        resolute::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
    )
    .expect("a log to write");
    let body = json!({"final_state": "completed", "total_turns": 1, "total_tool_calls": 0, "total_events": 4, "duration_sec": 3});
    log.append(resolute::events::Event::new(
        0,
        "2020-01-01T00:00:03Z",
        id,
        "session_end",
        body.as_object().cloned().expect("an object"),
    ))
    .expect("the end to append");
    resolute::session::Meta {
        session_id: id.to_string(),
        state: resolute::session::state::State::Running,
        project_path: "/tmp/project".into(),
        model_id: "test/model".into(),
        parent_session: None,
        last_seq: 0,
        log_version: resolute::session::SESSION_LOG_VERSION,
        min_reader: resolute::session::SESSION_LOG_VERSION,
    }
    .write(&layout, policy)
    .expect("the stale meta to write");
}

#[test]
fn a_reply_to_a_session_its_log_says_ended_does_not_carry_it_on() {
    let telegram = FakeTelegram::start();
    let fixture = Fixture::new("deploy-log-ended");
    fixture.write_config(&config_reaching(&telegram, true));
    an_agent_on_telegram(&fixture);
    a_session_that_said(&fixture, "s_deploy07", "all done", "finished");
    its_log_says_it_ended_and_its_meta_still_says_running(&fixture, "s_deploy07");

    let held = loaded(&fixture);
    resolute::daemon::deploy::send_conversation(&layout_of(&fixture), Some(&held), "s_deploy07", "telegram", CHAT)
        .expect("the conversation to send");
    let binding = binding_for(&fixture, "courier").expect("a binding");
    let offered = resolute::agents::connector::resumable(
        &binding,
        resolute::agents::wake::epoch_now(),
        resolute::agents::connector::DEFAULT_RESUME_TIMEOUT_HOURS,
    );
    let resolute::agents::platform::PriorSession::Active(session) = offered else {
        return;
    };
    let resumed = resolute::session::live::LiveSession::resume(
        &layout_of(&fixture),
        resolute::storage::perms::Policy::default(),
        resolute::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
        &session,
    );
    assert!(
        resumed.as_ref().is_err_and(|said| said.contains("already ended")),
        "session {session}'s log says it completed and its meta.json still says running; \
         the send bound it from meta.json as live, and a reply in that chat carried the \
         finished session on instead of starting a new one"
    );
}

#[test]
fn with_no_agent_on_the_platform_the_send_says_the_reply_starts_fresh() {
    let telegram = FakeTelegram::start();
    let fixture = Fixture::new("deploy-unowned");
    fixture.write_config(&config_reaching(&telegram, true));
    a_session_that_said(&fixture, "s_deploy03", "anyone there", "sent anyway");

    let held = loaded(&fixture);
    let answered = resolute::daemon::deploy::send_conversation(
        &layout_of(&fixture),
        Some(&held),
        "s_deploy03",
        "telegram",
        CHAT,
    )
    .expect("the conversation still sends");

    assert_eq!(telegram.sent().len(), 1, "the conversation was not sent");
    assert!(
        answered.get("continues_as").is_some_and(Value::is_null),
        "an agent was named with none on the platform: {answered}"
    );
    let said = answered
        .get("continues")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        said.contains("starts a new conversation"),
        "the operator is not told the reply will not carry on: {said}"
    );
    assert!(
        binding_for(&fixture, "courier").is_none(),
        "a binding was written for an agent that is not on the platform"
    );
}

#[test]
fn a_platform_with_no_token_is_refused_by_name_and_nothing_is_bound() {
    let telegram = FakeTelegram::start();
    let fixture = Fixture::new("deploy-untokened");
    fixture.write_config(&config_reaching(&telegram, false));
    an_agent_on_telegram(&fixture);
    a_session_that_said(&fixture, "s_deploy04", "no token here", "so nothing goes");

    let held = loaded(&fixture);
    let refusal = resolute::daemon::deploy::send_conversation(
        &layout_of(&fixture),
        Some(&held),
        "s_deploy04",
        "telegram",
        CHAT,
    )
    .expect_err("a send with no token must be refused");
    assert!(
        refusal.message().contains("platforms.telegram.token"),
        "the refusal does not name the key that fixes it: {}",
        refusal.message()
    );
    assert!(telegram.sent().is_empty(), "something was sent regardless");
    assert!(
        binding_for(&fixture, "courier").is_none(),
        "a refused send still bound the session to the chat"
    );
}

#[test]
fn a_chat_that_refuses_the_message_binds_nothing() {
    let telegram = FakeTelegram::start();
    telegram.refuse_with(403);
    let fixture = Fixture::new("deploy-refused");
    fixture.write_config(&config_reaching(&telegram, true));
    an_agent_on_telegram(&fixture);
    a_session_that_said(&fixture, "s_deploy05", "into a closed chat", "never lands");

    let held = loaded(&fixture);
    let refusal = resolute::daemon::deploy::send_conversation(
        &layout_of(&fixture),
        Some(&held),
        "s_deploy05",
        "telegram",
        CHAT,
    )
    .expect_err("a chat that refuses the message must refuse the deploy");
    assert!(
        refusal.is_the_callers_fault() && !refusal.told().contains(resolute::refusal::THE_DAEMONS_FAULT),
        "Telegram's answer about the chat or the token was told as a fault in Resolute: {}",
        refusal.told()
    );
    assert!(
        refusal.message().contains("platforms.telegram.token") && refusal.message().contains("403"),
        "the refusal does not carry Telegram's answer and the key to check: {}",
        refusal.message()
    );
    assert!(
        !refusal.message().contains(TOKEN),
        "the refusal carries the bot token: {}",
        refusal.message()
    );
    assert!(
        binding_for(&fixture, "courier").is_none(),
        "the session was bound to a chat the message never reached, so a reply there \
         would resume a conversation nobody has seen"
    );
}

#[test]
fn control_a_platform_that_fails_on_its_own_side_is_not_blamed_on_the_operator() {
    let telegram = FakeTelegram::start();
    telegram.refuse_with(502);
    let fixture = Fixture::new("deploy-platform-down");
    fixture.write_config(&config_reaching(&telegram, true));
    an_agent_on_telegram(&fixture);
    a_session_that_said(&fixture, "s_deploy06", "while it is down", "never lands");

    let held = loaded(&fixture);
    let refusal = resolute::daemon::deploy::send_conversation(
        &layout_of(&fixture),
        Some(&held),
        "s_deploy06",
        "telegram",
        CHAT,
    )
    .expect_err("a platform that fails must refuse the deploy");
    assert!(
        !refusal.is_the_callers_fault(),
        "a 502 from the platform was told as a mistake in the token or destination: {}",
        refusal.told()
    );
    assert!(
        !refusal.told().ends_with(resolute::refusal::THE_DAEMONS_FAULT)
            && !refusal.told().contains(resolute::refusal::THE_DAEMONS_FAULT)
            && refusal.told().contains("between here and Telegram"),
        "a 502 from the platform was told as a fault in Resolute: {}",
        refusal.told()
    );
}

#[test]
fn every_platform_this_build_sends_to_is_offered_whether_or_not_it_is_configured() {
    let telegram = FakeTelegram::start();
    let fixture = Fixture::new("deploy-offers");
    fixture.write_config(&config_reaching(&telegram, true));

    let held = loaded(&fixture);
    let offered = resolute::daemon::deploy::where_it_can_send(Some(&held));
    let rows = offered.as_array().expect("an array of targets");
    assert_eq!(
        rows.len(),
        resolute::daemon::deploy::PLATFORMS.len(),
        "the menu is offered fewer targets than the build sends to: {offered}"
    );
    for platform in resolute::daemon::deploy::PLATFORMS {
        let row = rows
            .iter()
            .find(|row| row.get("id").and_then(Value::as_str) == Some(platform.as_str()))
            .unwrap_or_else(|| panic!("{} is not offered at all: {offered}", platform.as_str()));
        assert!(
            row.get("label")
                .and_then(Value::as_str)
                .is_some_and(|label| !label.is_empty()),
            "{} is offered with no label to show: {row}",
            platform.as_str()
        );
        assert!(
            row.get("destination_asked_for")
                .and_then(Value::as_str)
                .is_some_and(|asked| !asked.is_empty()),
            "{} is offered without saying what to type: {row}",
            platform.as_str()
        );
    }
    let configured: Vec<&str> = rows
        .iter()
        .filter(|row| row.get("configured") == Some(&Value::Bool(true)))
        .filter_map(|row| row.get("id").and_then(Value::as_str))
        .collect();
    assert_eq!(
        configured,
        vec!["telegram"],
        "the configured flag does not follow the token that is actually set: {offered}"
    );
}

mod the_menu {
    use super::common::reads;

    fn repository() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .expect("the crate lives at <repo>/crates/resolute")
            .to_path_buf()
    }

    fn menu_source() -> String {
        reads::must_read(&repository().join("dashboard/src/components/DeployMenu.tsx"))
    }

    fn styles() -> String {
        reads::must_read(&repository().join("dashboard/src/styles.css"))
    }

    #[test]
    fn the_list_is_not_filtered_so_every_target_the_daemon_offers_is_shown() {
        let source = menu_source();
        assert!(
            source.contains("targets.map("),
            "the menu does not render the targets it was given"
        );
        for narrowing in [
            "targets.filter(",
            ".filter((target)",
            ".filter((t) => t.configured",
        ] {
            assert!(
                !source.contains(narrowing),
                "the menu narrows the list with `{narrowing}`, so a platform the daemon \
                 offers never appears and an operator cannot see it is there to configure"
            );
        }
    }

    #[test]
    fn the_trigger_opens_whether_or_not_a_session_is_open() {
        let source = menu_source();
        let trigger = source
            .split("aria-haspopup=\"menu\"")
            .nth(1)
            .and_then(|rest| rest.split('>').next())
            .expect("the trigger button");
        assert!(
            !trigger.contains("disabled"),
            "the trigger is disabled, so the list of platforms cannot be reached at all \
             and an operator is told nothing about why: {trigger}"
        );
    }

    #[test]
    fn a_configured_target_and_an_unconfigured_one_are_told_apart_by_color() {
        let source = menu_source();
        assert!(
            source.contains("menuItem--ready") && source.contains("menuItem--off"),
            "the menu marks configured and unconfigured targets the same way, so they \
             cannot be told apart on screen"
        );
        assert!(
            source.contains("target.configured ? 'menuItem menuItem--ready'"),
            "the color is decided by something other than the daemon's own `configured` \
             answer, so it stops meaning `a token is set for this platform`"
        );
        assert!(
            !source.contains("configured && session"),
            "the color is narrowed by whether a session is open, so a platform that is \
             configured reads as unconfigured whenever nothing is selected"
        );

        let css = styles();
        let color_of = |class: &str| {
            css.split(&format!(".{class} {{"))
                .nth(1)
                .and_then(|block| block.split('}').next())
                .and_then(|block| {
                    block
                        .lines()
                        .find(|line| line.trim_start().starts_with("color:"))
                        .map(|line| line.trim().to_string())
                })
                .unwrap_or_else(|| panic!("`{class}` sets no color, so nothing looks different"))
        };
        let ready = color_of("menuItem--ready");
        let off = color_of("menuItem--off");
        assert_ne!(
            ready, off,
            "a configured platform and an unconfigured one are painted the same color"
        );
    }

    #[test]
    fn asking_the_daemon_is_retried_when_the_menu_opens() {
        let source = menu_source();
        let effect = source
            .split("reply({ type: 'deploy.targets' })")
            .next()
            .and_then(|before| before.rsplit("useEffect(").next())
            .expect("the effect that asks");
        assert!(
            effect.contains("if (!open) return"),
            "the ask happens once on mount, so a single failed call leaves the menu \
             permanently empty with nothing on screen to say why"
        );
        assert!(
            source.contains("}, [open])"),
            "the effect does not run again when the menu opens"
        );
    }

    #[test]
    fn a_failed_ask_is_shown_in_the_menu_rather_than_a_tooltip() {
        let source = menu_source();
        assert!(
            source.contains("setCouldNotAsk"),
            "a failure to reach the daemon is not held anywhere the menu can render it"
        );
        assert!(
            source.contains("{couldNotAsk}"),
            "the failure is held and never drawn, so the menu is silently empty"
        );
        let trigger = source
            .split("aria-haspopup=\"menu\"")
            .nth(1)
            .and_then(|rest| rest.split('>').next())
            .expect("the trigger button");
        assert!(
            !trigger.contains("title="),
            "the only account of the failure is a hover tooltip, which an operator on a \
             touch screen never sees: {trigger}"
        );
    }

    #[test]
    fn the_operator_is_told_whether_the_session_carries_on_in_the_chat() {
        let source = menu_source();
        assert!(
            source.contains("held.continues"),
            "the daemon says whether a reply in that chat carries this session on, and \
             the page throws that answer away"
        );
    }
}

mod the_launch_link {
    use super::common::reads;

    fn repository() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .expect("the crate lives at <repo>/crates/resolute")
            .to_path_buf()
    }

    #[test]
    fn the_refusal_names_the_command_that_prints_a_new_link() {
        let said = resolute::daemon::browser::NOT_AUTHORIZED;
        assert!(
            said.contains("opens one page once"),
            "the refusal does not say a launch link works once, so an operator reopens a \
             used link and is refused again: {said}"
        );
        assert!(
            said.contains("resolute dashboard"),
            "the refusal does not name the command that prints a new link: {said}"
        );
    }

    #[test]
    fn a_launch_link_is_handed_over_once() {
        let access = resolute::daemon::browser::Access::new(
            "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90".to_string(),
            resolute::daemon::browser::UNREACHED_GRACE,
        );
        let launch = access.launch_token();
        let first = access.exchange_launch_token(&launch, String::new()).expect("the first exchange");
        let again = access.exchange_launch_token(&launch, String::new());
        assert_eq!(
            again.as_ref().err().map(String::as_str),
            Some(resolute::daemon::browser::LINK_ALREADY_USED),
            "the same launch link was traded for a second browser token, so a link left in a \
             shell history or a log opens the dashboard for anyone who finds it"
        );
        let next = access.launch_token();
        let renewed = access
            .exchange_launch_token(&next, String::new())
            .expect("the page could not renew with the successor the daemon handed it");
        assert!(
            access.exchange_launch_token(&next, String::new()).is_err(),
            "the successor handed to one page worked twice"
        );
        assert!(
            access.find(&first).is_some() && access.find(&renewed).is_some(),
            "a renewal invalidated the browser that renewed"
        );
        let fresh = access.launch_token();
        assert!(
            access.exchange_launch_token(&fresh, String::new()).is_ok(),
            "a new link asked for after the first was spent did not work"
        );
    }

    #[test]
    fn a_link_from_a_previous_daemon_is_told_apart_from_a_page_that_lost_its_token() {
        let stale = resolute::daemon::browser::LINK_IS_NOT_THIS_DAEMONS;
        let lost = resolute::daemon::browser::NOT_AUTHORIZED;
        assert_ne!(
            stale, lost,
            "a launch link this daemon never minted and a page that dropped the token it \
             was given are different faults with different fixes, and the operator is \
             handed one sentence for both"
        );
        assert!(
            stale.contains("resolute dashboard"),
            "the only fix for a link from before a restart is a new link, and the \
             message does not name the command that prints one: {stale}"
        );
        assert!(
            !stale.contains("Open the launch link again"),
            "the message tells the operator to reopen a link that can never work again, \
             which is the advice that belongs to the other refusal"
        );
        let absent = resolute::daemon::browser::NO_LINK_AT_ALL;
        assert!(
            absent != stale && absent != lost,
            "a request carrying no link at all is answered with a sentence about a link"
        );
        assert!(
            absent.contains("#t="),
            "the message does not name the part of the address that is missing: {absent}"
        );
    }

    #[test]
    fn refusing_a_launch_link_leaves_a_log_line_that_does_not_carry_the_link() {
        let source =
            reads::must_read(&repository().join("crates/resolute/src/daemon/dashboard.rs"));
        let exchange = source
            .split_once("fn hand_back_a_token(")
            .and_then(|(_, after)| after.split_once("\n}\n"))
            .map(|(body, _)| body)
            .expect(
                "the exchange could not be found, so this test reads a region of the file \
                 that is not the one it names",
            );
        assert!(
            exchange.contains("log.write("),
            "a launch link the daemon refuses is the commonest way an operator is locked \
             out, and the exchange writes nothing, so it cannot be told from a browser \
             that never arrived"
        );
        let written = exchange
            .split_once("log.write(")
            .and_then(|(_, after)| after.split_once("));"))
            .map(|(call, _)| call)
            .expect(
                "the log line could not be read back, so nothing here checks what it \
                 carries",
            );
        assert!(
            written.contains("presented"),
            "the log line never mentions whether a credential was presented, so the \
             walk below that holds it to `.is_empty()` checks nothing: {written}"
        );
        for at in written.match_indices("presented") {
            let rest = &written[at.0 + "presented".len()..];
            assert!(
                rest.starts_with(".is_empty()"),
                "the log line reaches for the presented link as something other than a \
                 test of whether one was sent, so a credential lands in a log file: \
                 {written}"
            );
        }
    }

    #[test]
    fn a_request_with_no_token_is_written_to_the_daemon_log() {
        let source =
            reads::must_read(&repository().join("crates/resolute/src/daemon/dashboard.rs"));
        let refusal = source
            .split_once("as_json(stream, 401, \"Unauthorized\", &reply)")
            .and_then(|(before, _)| before.rsplit_once("let Some(browser)"))
            .map(|(_, branch)| branch)
            .expect(
                "the 401 branch could not be found, so this test reads a region of the \
                 file that is not the one it names",
            );
        assert!(
            refusal.contains("log.write("),
            "a refused token is the one failure an operator actually meets and it is \
             written nowhere, so a page that never arrived and a page refused at the \
             door read the same from the daemon's side"
        );
        assert!(
            refusal.contains("no token") && refusal.contains("did not mint"),
            "the log does not tell an absent token from a stale one, which are different \
             faults with different fixes"
        );
    }

    #[test]
    fn the_log_line_never_carries_the_token_itself() {
        let source =
            reads::must_read(&repository().join("crates/resolute/src/daemon/dashboard.rs"));
        let refusal = source
            .split_once("as_json(stream, 401, \"Unauthorized\", &reply)")
            .and_then(|(before, _)| before.rsplit_once("let Some(browser)"))
            .map(|(_, branch)| branch)
            .expect(
                "the 401 branch could not be found, so this test reads a region of the \
                 file that is not the one it names",
            );
        let written = refusal
            .split_once("log.write(")
            .and_then(|(_, after)| after.split_once("));"))
            .map(|(call, _)| call)
            .expect(
                "the branch writes nothing to the log, so there is no log line to hold \
                 the token out of",
            );
        assert!(
            written.contains("presented"),
            "the log line never mentions whether a credential was presented, so the \
             walk below that holds it to `.is_empty()` checks nothing: {written}"
        );
        for at in written.match_indices("presented") {
            let rest = &written[at.0 + "presented".len()..];
            assert!(
                rest.starts_with(".is_empty()"),
                "the log line reaches for the presented token as something other than a \
                 test of whether one was sent, so the token itself lands in a log file \
                 in plain text: {written}"
            );
        }
    }
}
