use serde_json::{Value, json};

use crate::agents::connector::Platform;
use crate::refusal::Refusal;
use crate::storage::Layout;
use crate::storage::perms::Policy;

pub static PLATFORMS: &[Platform] = &[Platform::Slack, Platform::Discord, Platform::Telegram];

pub fn label(platform: Platform) -> &'static str {
    match platform {
        Platform::Telegram => "Telegram",
        Platform::Discord => "Discord",
        Platform::Slack => "Slack",
    }
}

pub fn destination_problem(platform: Platform, destination: &str) -> Option<String> {
    let digits = |text: &str| !text.is_empty() && text.chars().all(|c| c.is_ascii_digit());
    let fits = match platform {
        Platform::Telegram => {
            digits(destination.strip_prefix('-').unwrap_or(destination))
                || destination.strip_prefix('@').is_some_and(|name| {
                    (5..=32).contains(&name.len())
                        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                })
        }
        Platform::Discord => digits(destination),
        Platform::Slack => {
            !destination.is_empty()
                && destination
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '#' | '-' | '_' | '.'))
        }
    };
    (!fits).then(|| {
        format!(
            "`{destination}` is not a {} {}. {}",
            label(platform),
            destination_asked_for(platform).to_lowercase(),
            match platform {
                Platform::Telegram => {
                    "A chat id is a number, negative for a group, or an @name of 5 to 32 \
                     letters, digits and underscores."
                }
                Platform::Discord => {
                    "A channel id is the number Discord shows under Copy Channel ID."
                }
                Platform::Slack => {
                    "A channel id is letters and digits, like C0123ABCD, or a channel \
                     name such as #general."
                }
            }
        )
    })
}

pub fn destination_asked_for(platform: Platform) -> &'static str {
    match platform {
        Platform::Telegram => "Chat id",
        Platform::Discord => "Channel id",
        Platform::Slack => "Channel id",
    }
}

fn token_is_configured(config: Option<&crate::config::Config>, platform: Platform) -> bool {
    config
        .and_then(|held| held.get(&format!("platforms.{}.token", platform.as_str())))
        .and_then(|entry| entry.node.as_str())
        .is_some_and(|token| !token.trim().is_empty())
}

pub fn where_it_can_send(config: Option<&crate::config::Config>) -> Value {
    json!(
        PLATFORMS
            .iter()
            .map(|platform| json!({
                "id": platform.as_str(),
                "label": label(*platform),
                "destination_asked_for": destination_asked_for(*platform),
                "configured": token_is_configured(config, *platform),
            }))
            .collect::<Vec<_>>()
    )
}

pub const A_DEVICE: &str = "device:";

pub fn devices_it_can_hand_to(home: &std::path::Path) -> Vec<Value> {
    super::devices::read_the_book(home)
        .map(|book| {
            book.paired
                .iter()
                .map(|row| json!({
                    "id": format!("{A_DEVICE}{}", row.id),
                    "label": row.label,
                    "destination_asked_for": null,
                    "configured": true,
                    "hands_over": true,
                }))
                .collect()
        })
        .unwrap_or_default()
}

pub fn conversation(layout: &Layout, session: &str) -> Result<String, Refusal> {
    let log = crate::events::log::EventLog::open(
        layout,
        session,
        crate::storage::perms::Policy::configured_for_operator(),
        crate::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
    )
    .map_err(|err| {
        Refusal::of_the_caller(format!(
            "The event log for session {session} cannot be opened: {err}"
        ))
    })?;

    let events = log.read_all().map_err(|err| {
        Refusal::of_the_daemon(format!(
            "The event log for session {session} cannot be read: {err}"
        ))
    })?;

    let mut out = String::new();
    for event in &events {
        let who = match event.event_type.as_str() {
            "user_msg" => "Operator",
            "model_turn" => "Agent",
            _ => continue,
        };
        let said = match log.content(event) {
            Ok(Some(said)) => said,
            Ok(None) => continue,
            Err(err) => {
                return Err(Refusal::of_the_daemon(format!(
                    "What was said at event {} of session {session} could not be read, so the conversation was not sent with a gap in it: {err}. `resolute log {session}` shows what the log holds; send it again once that event reads.",
                    event.seq
                )));
            }
        };
        if said.trim().is_empty() {
            continue;
        }
        out.push_str(who);
        out.push_str(":\n");
        out.push_str(said.trim());
        out.push_str("\n\n");
    }

    if out.trim().is_empty() {
        return Err(Refusal::of_the_caller(format!(
            "Session {session} has nothing said in it yet, so there is nothing to send."
        )));
    }
    if let Some(partial) = log.reading_notice(session) {
        out.insert_str(0, &format!("{partial}\n\n"));
    }
    Ok(out)
}

pub fn send_conversation(
    layout: &Layout,
    config: Option<&crate::config::Config>,
    session: &str,
    platform: &str,
    destination: &str,
) -> Result<Value, Refusal> {
    let named = Platform::parse(platform).ok_or_else(|| {
        Refusal::of_the_caller(format!(
            "`{platform}` is not somewhere this build sends. It sends to {}.",
            PLATFORMS
                .iter()
                .map(|held| held.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))
    })?;
    let destination = destination.trim();
    if destination.is_empty() {
        return Err(Refusal::of_the_caller(format!(
            "Sending to {} needs somewhere to send it. Give the {}.",
            label(named),
            destination_asked_for(named).to_lowercase()
        )));
    }
    if let Some(problem) = destination_problem(named, destination) {
        return Err(Refusal::of_the_caller(problem));
    }
    if !token_is_configured(config, named) {
        return Err(Refusal::of_the_caller(format!(
            "No {} token is configured, so the daemon cannot send anything there. Set \
             `platforms.{}.token`.",
            label(named),
            named.as_str()
        )));
    }

    let body = conversation(layout, session)?;
    let parts = crate::daemon::platforms::deliver_to(named, config, destination, &body)
        .map_err(|said| crate::daemon::platforms::whose(named, said))?;
    let followed = match crate::daemon::platforms::the_own_agent_answers(config) {
        true => the_own_agent_follows(layout, config, named, destination, session),
        false => follow_the_conversation(layout, named, destination, session),
    };
    Ok(json!({
        "platform": named.as_str(),
        "destination": destination,
        "parts": parts,
        "continues_as": followed.agent,
        "continues": followed.said,
    }))
}

pub struct Following {
    pub agent: Option<String>,
    pub said: String,
}

pub fn agents_answering_on(layout: &Layout, platform: Platform) -> Vec<String> {
    crate::agents::identity::installed(layout)
        .into_iter()
        .filter(|agent| agent.platforms.identity(platform.as_str()).is_some())
        .map(|agent| agent.name)
        .collect()
}

fn the_own_agent_follows(
    layout: &Layout,
    config: Option<&crate::config::Config>,
    platform: Platform,
    destination: &str,
    session: &str,
) -> Following {
    let name = crate::daemon::platforms::the_own_agents_name(config);
    match crate::session::chosen::the_agent_a_resume_runs_as(layout, session, None) {
        Ok(None) => {}
        Ok(Some(agent)) => {
            return Following {
                agent: None,
                said: format!(
                    "This session runs as `{agent}`, and {name} (the install's own agent) answers {} while \
                     `agent_runtime.multi_agent` is off, so a reply there starts a new conversation rather than carrying on this one.",
                    label(platform)
                ),
            };
        }
        Err(why) => return Following { agent: None, said: format!("A reply there starts a new conversation rather than carrying on this one: {why}") },
    }
    let ended = crate::session::Meta::read(layout, session).map(|meta| meta.state.is_terminal()).unwrap_or(false);
    let binding = crate::agents::connector::Binding {
        conversation: crate::agents::platform::Conversation::new(platform.as_str(), destination),
        agent: crate::daemon::platforms::THE_OWN_AGENT.to_string(),
        session: session.to_string(),
        last_active_ts: crate::agents::wake::epoch_now(),
        session_ended: ended,
    };
    match crate::agents::index::bind_conversation(layout, binding, Policy::default()) {
        Ok(()) => Following {
            agent: Some(name.clone()),
            said: match crate::agents::connector::conversation_is_private(platform, destination) {
                true => format!("{name} (the install's own agent) answers there, and a message in that chat carries on this session."),
                false => format!("{name} (the install's own agent) answers there, and a message in that chat carries on this session. It is a group chat: everyone in it can read this conversation's history, including anything it read from your shared memory, and from now on the session follows a group chat's rules."),
            },
        },
        Err(err) => Following {
            agent: None,
            said: format!("The conversation was sent, and it could not be tied to {name} (the install's own agent), so a reply there starts a new conversation rather than carrying on this one: {err}"),
        },
    }
}

fn follow_the_conversation(
    layout: &Layout,
    platform: Platform,
    destination: &str,
    session: &str,
) -> Following {
    let answering = agents_answering_on(layout, platform);
    let [agent] = answering.as_slice() else {
        if answering.is_empty() {
            return Following {
                agent: None,
                said: format!(
                    "No installed agent declares a {} identity, so a reply there starts a new \
                     conversation rather than carrying on this one. Give an agent a \
                     [platforms] entry for {} to have it follow you.",
                    label(platform),
                    platform.as_str()
                ),
            };
        }
        return Following {
            agent: None,
            said: format!(
                "{} agents declare a {} identity ({}), and a chat id alone does not say \
                 which bot this went to, so none of them is bound to this session. \
                 Leave only one agent with a [platforms] entry for {}.",
                answering.len(),
                label(platform),
                answering.join(", "),
                platform.as_str()
            ),
        };
    };

    let ended = crate::session::Meta::read(layout, session)
        .map(|meta| meta.state.is_terminal())
        .unwrap_or(false);

    let binding = crate::agents::connector::Binding {
        conversation: crate::agents::platform::Conversation::new(platform.as_str(), destination),
        agent: agent.clone(),
        session: session.to_string(),
        last_active_ts: crate::agents::wake::epoch_now(),
        session_ended: ended,
    };

    match crate::agents::index::bind_conversation(layout, binding, Policy::default()) {
        Ok(()) => Following {
            agent: Some(agent.clone()),
            said: format!(
                "`{agent}` answers there, and a message in that chat carries on this session."
            ),
        },
        Err(err) => Following {
            agent: None,
            said: format!(
                "The conversation was sent, and `{agent}` could not be bound to it, so a reply \
                 there starts a new conversation rather than carrying on this one: {err}"
            ),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_that_cannot_be_read_stops_the_send_rather_than_leaving_a_gap() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-deploy-gap-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = Layout::at(&dir);
        let path = layout.session_events("s-gap");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let event = |seq: u64, kind: &str, payload: serde_json::Value| {
            format!(
                "{}\n",
                json!({"seq": seq, "ts": crate::events::clock::iso8601(1_000_000_000), "session": "s-gap", "type": kind, "payload": payload})
            )
        };
        std::fs::write(
            &path,
            event(1, "user_msg", json!({"content": "what did you find?"}))
                + &event(2, "model_turn", json!({"content": "", "storage": "spilled", "blob_hash": "0".repeat(64)}))
                + &event(3, "user_msg", json!({"content": "thanks"})),
        )
        .unwrap();
        let sent = conversation(&layout, "s-gap");
        let _ = std::fs::remove_dir_all(&dir);
        let refused = sent.expect_err("the conversation was sent without the agent's answer in it");
        let said = refused.told();
        assert!(said.contains("event 2") && said.contains("could not be read"), "{said}");
    }

    #[test]
    fn a_destination_that_is_not_the_platforms_shape_is_refused_before_anything_is_sent() {
        for (platform, fits) in [
            (Platform::Discord, "1234567890123456789"),
            (Platform::Telegram, "-1001234567890"),
            (Platform::Telegram, "123456789"),
            (Platform::Telegram, "@team_channel"),
            (Platform::Slack, "C0123ABCD"),
            (Platform::Slack, "#general"),
        ] {
            assert_eq!(destination_problem(platform, fits), None, "{fits} was refused");
        }
        for (platform, refused) in [
            (Platform::Discord, "123/../../users/@me"),
            (Platform::Discord, "general"),
            (Platform::Telegram, "not a chat"),
            (Platform::Telegram, "@abc"),
            (Platform::Slack, "C0123 ABCD"),
            (Platform::Slack, "https://example.com/hook"),
        ] {
            let said = destination_problem(platform, refused)
                .unwrap_or_else(|| panic!("{refused} was taken as a {}", label(platform)));
            assert!(said.contains(refused), "the refusal does not name what was given: {said}");
        }
    }
}
