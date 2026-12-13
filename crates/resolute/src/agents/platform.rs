#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Conversation {
    pub platform: String,
    pub id: String,
}

impl Conversation {
    pub fn new(platform: &str, id: &str) -> Conversation {
        Conversation {
            platform: platform.to_string(),
            id: id.to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Incoming {
    pub conversation: Conversation,
    pub bot_identity: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Routed {
    NewSession {
        agent: String,
        user_msg: String,
    },
    ResumeSession {
        agent: String,
        session: String,
        user_msg: String,
    },
    NoAgent {
        bot_identity: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PriorSession {
    None,
    Active(String),
    Ended(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Router {
    identities: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdentityTaken {
    pub bot_identity: String,
    pub held_by: String,
}

impl std::fmt::Display for IdentityTaken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Bot identity `{}` is already routed to agent `{}`. One bot is one agent; two agents \
             on a platform need two bots.",
            self.bot_identity, self.held_by
        )
    }
}

impl Router {
    pub fn new() -> Router {
        Router::default()
    }

    pub fn register(&mut self, bot_identity: &str, agent: &str) -> Result<(), IdentityTaken> {
        if let Some((_, held_by)) = self.identities.iter().find(|(id, _)| id == bot_identity) {
            if held_by == agent {
                return Ok(());
            }
            return Err(IdentityTaken {
                bot_identity: bot_identity.to_string(),
                held_by: held_by.clone(),
            });
        }
        self.identities
            .push((bot_identity.to_string(), agent.to_string()));
        Ok(())
    }

    pub fn agent_for(&self, bot_identity: &str) -> Option<&str> {
        self.identities
            .iter()
            .find(|(id, _)| id == bot_identity)
            .map(|(_, agent)| agent.as_str())
    }

    pub fn register_agent(
        &mut self,
        agent: &str,
        platforms: &super::identity::Platforms,
    ) -> Result<(), IdentityTaken> {
        for (_, identity) in &platforms.identities {
            self.register(identity, agent)?;
        }
        Ok(())
    }

    pub fn route(&self, incoming: &Incoming, prior: &PriorSession) -> Routed {
        let Some(agent) = self.agent_for(&incoming.bot_identity) else {
            return Routed::NoAgent {
                bot_identity: incoming.bot_identity.clone(),
            };
        };
        match prior {
            PriorSession::Active(session) => Routed::ResumeSession {
                agent: agent.to_string(),
                session: session.clone(),
                user_msg: incoming.text.clone(),
            },
            PriorSession::None | PriorSession::Ended(_) => Routed::NewSession {
                agent: agent.to_string(),
                user_msg: incoming.text.clone(),
            },
        }
    }
}

pub const PLATFORMS_ARE_OPTIONAL: &str = "Platform channels are one way to wake an agent, not the only way. A cron-scheduled, \
     task-assigned or agent-woken agent needs no platform identity.";

#[cfg(test)]
mod tests {
    use super::*;

    fn router() -> Router {
        let mut r = Router::new();
        r.register("@scout_research_bot", "scout").unwrap();
        r.register("writer_bot", "writer").unwrap();
        r
    }

    fn incoming(bot: &str, chat: &str) -> Incoming {
        Incoming {
            conversation: Conversation::new("telegram", chat),
            bot_identity: bot.to_string(),
            text: "what did you find?".into(),
        }
    }

    #[test]
    fn a_first_message_creates_a_session_with_the_message_as_the_user_msg() {
        assert_eq!(
            router().route(&incoming("@scout_research_bot", "1"), &PriorSession::None),
            Routed::NewSession {
                agent: "scout".into(),
                user_msg: "what did you find?".into(),
            }
        );
    }

    #[test]
    fn a_message_into_a_live_conversation_resumes_it() {
        assert_eq!(
            router().route(
                &incoming("@scout_research_bot", "1"),
                &PriorSession::Active("s_9f2c".into())
            ),
            Routed::ResumeSession {
                agent: "scout".into(),
                session: "s_9f2c".into(),
                user_msg: "what did you find?".into(),
            }
        );
    }

    #[test]
    fn a_conversation_whose_session_ended_starts_a_new_one() {
        assert_eq!(
            router().route(
                &incoming("@scout_research_bot", "1"),
                &PriorSession::Ended("s_old".into())
            ),
            Routed::NewSession {
                agent: "scout".into(),
                user_msg: "what did you find?".into(),
            }
        );
    }

    #[test]
    fn two_conversations_with_one_agent_are_two_sessions() {
        let r = router();
        let first = r.route(
            &incoming("@scout_research_bot", "chat-1"),
            &PriorSession::Active("s_one".into()),
        );
        let second = r.route(
            &incoming("@scout_research_bot", "chat-2"),
            &PriorSession::Active("s_two".into()),
        );
        assert_ne!(first, second);
    }

    #[test]
    fn a_message_to_an_unclaimed_bot_routes_nowhere() {
        assert_eq!(
            router().route(&incoming("@nobody_bot", "1"), &PriorSession::None),
            Routed::NoAgent {
                bot_identity: "@nobody_bot".into()
            }
        );
    }

    #[test]
    fn one_bot_identity_belongs_to_one_agent() {
        let mut r = router();
        let err = r
            .register("@scout_research_bot", "analyst")
            .expect_err("should refuse");
        assert_eq!(err.held_by, "scout");
        assert!(err.to_string().contains("two bots"), "{err}");
        assert_eq!(r.agent_for("@scout_research_bot"), Some("scout"));
    }

    #[test]
    fn re_registering_the_same_agent_is_idempotent() {
        let mut r = router();
        assert!(r.register("@scout_research_bot", "scout").is_ok());
    }

    #[test]
    fn an_agent_can_be_on_two_platforms_at_once() {
        let mut r = Router::new();
        let platforms = super::super::identity::Platforms {
            identities: vec![
                ("telegram".into(), "@scout_research_bot".into()),
                ("discord".into(), "scout_bot".into()),
            ],
        };
        r.register_agent("scout", &platforms).unwrap();
        assert_eq!(r.agent_for("@scout_research_bot"), Some("scout"));
        assert_eq!(r.agent_for("scout_bot"), Some("scout"));
    }

    #[test]
    fn an_agent_with_no_platform_identity_registers_nothing() {
        let mut r = Router::new();
        r.register_agent("cron-only", &super::super::identity::Platforms::default())
            .unwrap();
        assert_eq!(r.agent_for("cron-only"), None);
        assert!(PLATFORMS_ARE_OPTIONAL.contains("not the only way"));
    }

    #[test]
    fn a_conversation_is_keyed_by_platform_and_id() {
        assert_ne!(
            Conversation::new("telegram", "42"),
            Conversation::new("discord", "42")
        );
    }
}
