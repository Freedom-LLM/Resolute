use serde_json::Value;

pub const DEFAULT_API_BASE: &str = "https://discord.com/api/v10";

pub const DEFAULT_GATEWAY_URL: &str = "wss://gateway.discord.gg/?v=10&encoding=json";

pub const INTENTS: u64 = (1 << 9) | (1 << 12) | (1 << 15);

pub mod op {
    pub const DISPATCH: u64 = 0;
    pub const HEARTBEAT: u64 = 1;
    pub const IDENTIFY: u64 = 2;
    pub const RESUME: u64 = 6;
    pub const RECONNECT: u64 = 7;
    pub const INVALID_SESSION: u64 = 9;
    pub const HELLO: u64 = 10;
    pub const HEARTBEAT_ACK: u64 = 11;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub channel_id: String,
    pub guild_id: Option<String>,
    pub text: String,
    pub from: Option<String>,
    pub from_bot: bool,
    pub forwarded: bool,
    pub files: Vec<super::connector::FileSent>,
}

impl Message {
    pub fn conversation_id(&self) -> String {
        conversation_of(self.guild_id.as_deref(), &self.channel_id)
    }

    pub fn should_wake(&self) -> bool {
        !self.from_bot && !self.channel_id.is_empty() && !self.text.trim().is_empty()
    }
}

pub fn conversation_of(guild: Option<&str>, channel: &str) -> String {
    match guild {
        Some(guild) => format!("{guild}:{channel}"),
        None => format!("dm:{channel}"),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Hello {
        heartbeat_interval_ms: u64,
    },
    HeartbeatAck,
    HeartbeatRequest,
    Reconnect,
    InvalidSession {
        resumable: bool,
    },
    Ready {
        session_id: String,
        resume_url: Option<String>,
    },
    Message(Message),
    Interaction(Interaction),
    Press(Press),
    OtherDispatch,
    Ignored,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub event: Event,
    pub sequence: Option<u64>,
}

pub fn frame_from(body: &Value) -> Result<Frame, String> {
    let Some(opcode) = body.get("op").and_then(Value::as_u64) else {
        return Err("the gateway frame has no `op`".to_string());
    };
    let sequence = body.get("s").and_then(Value::as_u64);
    let data = body.get("d");
    let event = match opcode {
        op::HELLO => {
            let interval = data
                .and_then(|d| d.get("heartbeat_interval"))
                .and_then(Value::as_u64)
                .ok_or_else(|| "HELLO carried no heartbeat_interval".to_string())?;
            Event::Hello {
                heartbeat_interval_ms: interval,
            }
        }
        op::HEARTBEAT_ACK => Event::HeartbeatAck,
        op::HEARTBEAT => Event::HeartbeatRequest,
        op::RECONNECT => Event::Reconnect,
        op::INVALID_SESSION => Event::InvalidSession {
            resumable: data.and_then(Value::as_bool).unwrap_or(false),
        },
        op::DISPATCH => match body.get("t").and_then(Value::as_str) {
            Some("READY") => {
                let session_id = data
                    .and_then(|d| d.get("session_id"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| "READY carried no session_id".to_string())?
                    .to_string();
                Event::Ready {
                    session_id,
                    resume_url: data
                        .and_then(|d| d.get("resume_gateway_url"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                }
            }
            Some("MESSAGE_CREATE") => match data.and_then(message_from) {
                Some(message) => Event::Message(message),
                None => Event::OtherDispatch,
            },
            Some("INTERACTION_CREATE") => match data.and_then(interaction_from) {
                Some(interaction) => Event::Interaction(interaction),
                None => match data.and_then(press_from) {
                    Some(press) => Event::Press(press),
                    None => Event::OtherDispatch,
                },
            },
            _ => Event::OtherDispatch,
        },
        _ => Event::Ignored,
    };
    Ok(Frame { event, sequence })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlashCommand {
    Status,
    AgentList,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interaction {
    pub from: Option<String>,
    pub id: String,
    pub token: String,
    pub command: SlashCommand,
    pub channel_id: Option<String>,
    pub guild_id: Option<String>,
}

const APPLICATION_COMMAND: u64 = 2;

const MESSAGE_COMPONENT: u64 = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Press {
    pub id: String,
    pub token: String,
    pub custom_id: String,
    pub channel_id: String,
    pub guild_id: Option<String>,
    pub from: Option<String>,
}

impl Press {
    pub fn conversation_id(&self) -> String {
        conversation_of(self.guild_id.as_deref(), &self.channel_id)
    }
}

pub fn press_from(data: &Value) -> Option<Press> {
    if data.get("type").and_then(Value::as_u64)? != MESSAGE_COMPONENT {
        return None;
    }
    let user = data
        .get("member")
        .and_then(|member| member.get("user"))
        .or_else(|| data.get("user"));
    Some(Press {
        id: data.get("id").and_then(Value::as_str)?.to_string(),
        token: data.get("token").and_then(Value::as_str)?.to_string(),
        custom_id: data
            .get("data")
            .and_then(|inner| inner.get("custom_id"))
            .and_then(Value::as_str)?
            .to_string(),
        channel_id: data.get("channel_id").and_then(Value::as_str)?.to_string(),
        guild_id: data
            .get("guild_id")
            .and_then(Value::as_str)
            .map(str::to_string),
        from: user
            .and_then(|user| user.get("id"))
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

pub fn interaction_from(data: &Value) -> Option<Interaction> {
    if data.get("type").and_then(Value::as_u64)? != APPLICATION_COMMAND {
        return None;
    }
    let inner = data.get("data")?;
    if inner.get("name").and_then(Value::as_str)? != "resolute" {
        return None;
    }
    let first = inner.get("options").and_then(Value::as_array)?.first()?;
    let command = match first.get("name").and_then(Value::as_str)? {
        "status" => SlashCommand::Status,
        "agent" => match first
            .get("options")
            .and_then(Value::as_array)
            .and_then(|options| options.first())
            .and_then(|option| option.get("name"))
            .and_then(Value::as_str)?
        {
            "list" => SlashCommand::AgentList,
            _ => return None,
        },
        _ => return None,
    };
    Some(Interaction {
        from: data.get("member").and_then(|member| member.get("user")).or_else(|| data.get("user")).and_then(|user| user.get("id")).and_then(Value::as_str).map(str::to_string),
        id: data.get("id").and_then(Value::as_str)?.to_string(),
        token: data.get("token").and_then(Value::as_str)?.to_string(),
        command,
        channel_id: data
            .get("channel_id")
            .and_then(Value::as_str)
            .map(str::to_string),
        guild_id: data
            .get("guild_id")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

const TYPES_A_PERSON_WROTE: &[u64] = &[0, 19];

pub fn message_from(data: &Value) -> Option<Message> {
    if data
        .get("type")
        .and_then(Value::as_u64)
        .is_some_and(|kind| !TYPES_A_PERSON_WROTE.contains(&kind))
    {
        return None;
    }
    let channel_id = data.get("channel_id").and_then(Value::as_str)?.to_string();
    let guild_id = data
        .get("guild_id")
        .and_then(Value::as_str)
        .map(str::to_string);
    let author = data.get("author");
    let from = author
        .and_then(|a| a.get("id"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let from_bot = author
        .and_then(|a| a.get("bot"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let content = data
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let files: Vec<super::connector::FileSent> = data
        .get("attachments")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|attachment| {
                    Some(super::connector::FileSent {
                        name: attachment.get("filename").and_then(Value::as_str).unwrap_or("attachment").to_string(),
                        bytes: attachment.get("size").and_then(Value::as_u64),
                        locator: attachment.get("url").and_then(Value::as_str)?.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let text = if content.trim().is_empty() {
        match attachment_kind(data) {
            Some(kind) if !files.is_empty() => super::connector::file_note(kind),
            Some(kind) => super::connector::media_note(kind),
            None => String::new(),
        }
    } else {
        content
    };
    Some(Message {
        channel_id,
        guild_id,
        text,
        from,
        from_bot,
        files,
        forwarded: data.get("message_reference").and_then(|reference| reference.get("type")).and_then(Value::as_u64) == Some(1)
            || data.get("message_snapshots").and_then(Value::as_array).is_some_and(|snapshots| !snapshots.is_empty()),
    })
}

fn attachment_kind(data: &Value) -> Option<&'static str> {
    let first = data
        .get("attachments")
        .and_then(Value::as_array)
        .and_then(|list| list.first())?;
    let content_type = first
        .get("content_type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    Some(match content_type.split('/').next().unwrap_or_default() {
        "image" => "Photo",
        "audio" => "Voice message",
        "video" => "Video",
        _ => "Document",
    })
}

pub fn identify(token: &str, intents: u64) -> Value {
    serde_json::json!({
        "op": op::IDENTIFY,
        "d": {
            "token": token,
            "intents": intents,
            "properties": {
                "os": "linux",
                "browser": concat!("resolute/", env!("CARGO_PKG_VERSION")),
                "device": concat!("resolute/", env!("CARGO_PKG_VERSION")),
            }
        }
    })
}

pub fn resume_address(resume_url: Option<&str>, configured: &str) -> String {
    let Some(resume) = resume_url.filter(|url| url.starts_with("wss://") && !url.contains(['?', '#', ' '])) else {
        return configured.to_string();
    };
    match configured.split_once('?') {
        Some((_, query)) => format!("{}/?{query}", resume.trim_end_matches('/')),
        None => resume.to_string(),
    }
}

pub fn resume_payload(token: &str, session_id: &str, sequence: Option<u64>) -> Value {
    serde_json::json!({
        "op": op::RESUME,
        "d": {
            "token": token,
            "session_id": session_id,
            "seq": sequence,
        }
    })
}

pub fn heartbeat(sequence: Option<u64>) -> Value {
    serde_json::json!({ "op": op::HEARTBEAT, "d": sequence })
}

pub fn scrub_token(message: &str, token: &str) -> String {
    if token.is_empty() {
        return message.to_string();
    }
    crate::sandbox::redaction::Redactor::new().with_known("discord.token", token).redact(message).0
}

const SUB_COMMAND: u64 = 1;
const SUB_COMMAND_GROUP: u64 = 2;

pub fn command_declaration() -> Value {
    serde_json::json!([{
        "name": "resolute",
        "description": "Ask Resolute about this agent",
        "options": [
            {
                "name": "status",
                "description": "Agents installed and how many are active",
                "type": SUB_COMMAND,
            },
            {
                "name": "agent",
                "description": "Agent commands",
                "type": SUB_COMMAND_GROUP,
                "options": [{
                    "name": "list",
                    "description": "List installed agents and their state",
                    "type": SUB_COMMAND,
                }],
            },
        ],
    }])
}

pub fn answer(layout: &crate::storage::Layout, command: &SlashCommand) -> String {
    let agents = crate::agents::identity::installed(layout);
    match command {
        SlashCommand::AgentList => {
            let faults = crate::agents::identity::faults(layout);
            let mut said = String::new();
            if !faults.is_empty() {
                crate::daemon::log::fault(layout, &format!("chat agent listing: {}", faults.join("; ")));
                said.push_str(super::chat_words::SOME_AGENTS_CANNOT_BE_READ);
            }
            if agents.is_empty() {
                said.push_str(match faults.is_empty() {
                    true => "No agents installed.",
                    false => "No agent could be read.",
                });
                return said;
            }
            let mut out = said;
            out.push_str(&format!("**{} agent(s)**\n", agents.len()));
            for agent in &agents {
                out.push_str(&format!(
                    "`{}`  {}  {}\n",
                    agent.name,
                    agent.version,
                    crate::agents::index::state_of(layout, &agent.name)
                        .map(|state| state.as_str().to_string())
                        .unwrap_or_else(|_| "cannot be read".to_string())
                ));
            }
            out
        }
        SlashCommand::Status => {
            let mut active = 0;
            let mut unknown = 0;
            for agent in &agents {
                match crate::agents::index::state_of(layout, &agent.name) {
                    Ok(crate::agents::lifecycle::State::Active) => active += 1,
                    Ok(_) => {}
                    Err(_) => unknown += 1,
                }
            }
            let mut said = format!(
                "**Resolute**\n{} agent(s) installed, {active} active.",
                agents.len()
            );
            if unknown > 0 {
                said.push_str(&format!(
                    " The state of {unknown} could not be read, so the active count may be short."
                ));
            }
            let unread = crate::agents::identity::faults(layout).len();
            if unread > 0 {
                said.push_str(&format!(
                    " {unread} more could not be read at all; `/resolute agent list` gives the repair advice."
                ));
            }
            said
        }
    }
}

pub const FILE_HOSTS: &[&str] = &["cdn.discordapp.com", "media.discordapp.net"];

pub struct Api {
    base: String,
    token: String,
    client: reqwest::Client,
}

impl Api {
    pub fn new(base: &str, token: &str, timeout: std::time::Duration) -> Result<Api, String> {
        let client = crate::security::outbound::a_client_that_stays_where_it_was_sent()
            .timeout(timeout)
            .build()
            .map_err(|err| scrub_token(&err.to_string(), token))?;
        Ok(Api {
            base: base.trim_end_matches('/').to_string(),
            token: token.to_string(),
            client,
        })
    }

    fn authorization(&self) -> String {
        format!("Bot {}", self.token)
    }

    async fn get(&self, path: &str) -> Result<Value, String> {
        let response = self
            .client
            .get(format!("{}{path}", self.base))
            .header("Authorization", self.authorization())
            .send()
            .await
            .map_err(|err| scrub_token(&err.to_string(), &self.token))?;
        self.body(response).await
    }

    async fn post(&self, path: &str, body: Value) -> Result<Value, String> {
        let response = self
            .client
            .post(format!("{}{path}", self.base))
            .header("Authorization", self.authorization())
            .json(&body)
            .send()
            .await
            .map_err(|err| scrub_token(&err.to_string(), &self.token))?;
        self.body(response).await
    }

    pub async fn respond_to_interaction(
        &self,
        interaction: &Interaction,
        content: &str,
    ) -> Result<(), String> {
        self.post(
            &format!(
                "/interactions/{}/{}/callback",
                interaction.id, interaction.token
            ),
            serde_json::json!({
                "type": 4,
                "data": { "content": without_masked_links(content), "flags": EPHEMERAL | SUPPRESS_EMBEDS, "allowed_mentions": mentions_nobody() },
            }),
        )
        .await
        .map(|_| ())
        .map_err(|why| scrub_token(&why, &interaction.token))
    }

    pub async fn answer_press(&self, press: &Press, content: &str) -> Result<(), String> {
        self.post(
            &format!("/interactions/{}/{}/callback", press.id, press.token),
            serde_json::json!({
                "type": 4,
                "data": { "content": without_masked_links(content), "flags": EPHEMERAL | SUPPRESS_EMBEDS, "allowed_mentions": mentions_nobody() },
            }),
        )
        .await
        .map(|_| ())
        .map_err(|why| scrub_token(&why, &press.token))
    }

    pub async fn ask(&self, channel_id: &str, text: &str, controls: &[(String, String)]) -> Result<(), String> {
        let buttons: Vec<Value> = controls
            .iter()
            .map(|(label, custom_id)| {
                serde_json::json!({
                    "type": 2,
                    "style": if custom_id.ends_with(":deny") {
                        4
                    } else if custom_id.ends_with(":session") {
                        1
                    } else {
                        3
                    },
                    "label": label,
                    "custom_id": custom_id,
                })
            })
            .collect();
        let mut parts = plain_parts_for(text);
        let last = parts.pop().unwrap_or_default();
        if !parts.is_empty() {
            super::connector::send_in_parts(parts, |part| async move {
                self.post_part(
                    &format!("/channels/{channel_id}/messages"),
                    serde_json::json!({ "content": part, "flags": SUPPRESS_EMBEDS, "allowed_mentions": mentions_nobody() }),
                )
                .await
                .map(|_| ())
            })
            .await?;
        }
        self.post(
            &format!("/channels/{channel_id}/messages"),
            serde_json::json!({
                "content": last,
                "flags": SUPPRESS_EMBEDS,
                "allowed_mentions": mentions_nobody(),
                "components": [{ "type": 1, "components": buttons }],
            }),
        )
        .await
        .map(|_| ())
    }

    async fn put(&self, path: &str, body: Value) -> Result<Value, String> {
        let response = self
            .client
            .put(format!("{}{path}", self.base))
            .header("Authorization", self.authorization())
            .json(&body)
            .send()
            .await
            .map_err(|err| scrub_token(&err.to_string(), &self.token))?;
        self.body(response).await
    }

    async fn body(&self, response: reqwest::Response) -> Result<Value, String> {
        self.body_part(response).await.map_err(|refused| refused.why)
    }

    async fn body_part(&self, response: reqwest::Response) -> Result<Value, super::connector::PartRefused> {
        let plainly = super::connector::PartRefused::plainly;
        let status = response.status();
        let header_wait = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let text = crate::security::outbound::read_peer_text(response).await
            .map_err(|err| plainly(scrub_token(&err.to_string(), &self.token)))?;
        if !status.is_success() {
            let parsed = serde_json::from_str::<Value>(&text).ok();
            let described = parsed
                .as_ref()
                .and_then(|body| {
                    body.get("message")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .unwrap_or_else(|| text.clone());
            let wait = parsed
                .as_ref()
                .and_then(|body| body.get("retry_after"))
                .map(Value::to_string)
                .or(header_wait)
                .filter(|_| status.as_u16() == 429);
            return Err(super::connector::PartRefused {
                why: scrub_token(&format!("Discord returned {status}: {described}"), &self.token),
                wait: super::connector::seconds_to_wait(wait.as_deref()),
            });
        }
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|err| plainly(scrub_token(&err.to_string(), &self.token)))
    }

    async fn post_part(&self, path: &str, body: Value) -> Result<Value, super::connector::PartRefused> {
        let response = self
            .client
            .post(format!("{}{path}", self.base))
            .header("Authorization", self.authorization())
            .json(&body)
            .send()
            .await
            .map_err(|err| super::connector::PartRefused::plainly(scrub_token(&err.to_string(), &self.token)))?;
        self.body_part(response).await
    }

    pub async fn account(&self, sender: &str) -> Result<Value, String> {
        let user = self.get(&format!("/users/{sender}")).await?;
        Ok(serde_json::json!({"username":user["username"],"display_name":user["global_name"].as_str().filter(|name| !name.is_empty()).or_else(|| user["username"].as_str())}))
    }

    pub async fn private_channel(&self, channel: &str) -> bool {
        self.get(&format!("/channels/{channel}")).await.is_ok_and(|body| body["type"].as_u64() == Some(1))
    }

    pub async fn identity(&self) -> Result<String, String> {
        let body = self.get("/users/@me").await?;
        body.get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| "/users/@me returned no id".to_string())
    }

    pub async fn application_id(&self) -> Result<String, String> {
        let body = self.get("/applications/@me").await?;
        body.get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| "/applications/@me returned no id".to_string())
    }

    pub async fn register_commands(&self, application_id: &str) -> Result<(), String> {
        self.put(
            &format!("/applications/{application_id}/commands"),
            command_declaration(),
        )
        .await
        .map(|_| ())
    }

    pub async fn send_file(&self, channel_id: &str, name: &str, media_type: &str, bytes: &[u8]) -> Result<(), String> {
        let payload = serde_json::json!({ "allowed_mentions": mentions_nobody(), "attachments": [{ "id": 0, "filename": name }] });
        let (content_type, body) = super::connector::Form::new().text("payload_json", &payload.to_string()).file("files[0]", name, media_type, bytes).finish();
        let response = self
            .client
            .post(format!("{}/channels/{channel_id}/messages", self.base))
            .header("Authorization", self.authorization())
            .header("Content-Type", content_type)
            .body(body)
            .send()
            .await
            .map_err(|err| scrub_token(&err.to_string(), &self.token))?;
        self.body_part(response).await.map(|_| ()).map_err(|refused| refused.why)
    }

    pub async fn fetch(&self, url: &str, most: u64) -> Result<Vec<u8>, String> {
        let url = super::connector::fetched_from(url, &self.base, FILE_HOSTS)?;
        let response = self.client.get(url).send().await.map_err(|err| scrub_token(&err.to_string(), &self.token))?;
        super::connector::fetched_within(response, most).await.map_err(|why| scrub_token(&why, &self.token))
    }

    pub async fn typing(&self, channel_id: &str) -> Result<(), String> {
        self.post(&format!("/channels/{channel_id}/typing"), serde_json::json!({})).await.map(|_| ())
    }

    pub async fn send(&self, channel_id: &str, text: &str) -> Result<usize, String> {
        super::connector::send_in_parts(parts_for(text), |part| async move {
            self.post_part(
                &format!("/channels/{channel_id}/messages"),
                serde_json::json!({ "content": part, "flags": SUPPRESS_EMBEDS, "allowed_mentions": mentions_nobody() }),
            )
            .await
            .map(|_| ())
        })
        .await
    }
}

const EPHEMERAL: u64 = 1 << 6;
const SUPPRESS_EMBEDS: u64 = 1 << 2;

fn mentions_nobody() -> Value {
    serde_json::json!({ "parse": [] })
}

fn without_masked_links(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() + 8);
    let mut at = 0;
    while at < chars.len() {
        let ch = chars[at];
        if ch == '`' {
            let run = chars[at..].iter().take_while(|next| **next == '`').count();
            if let Some(closes) = closing_run(&chars, at + run, run) {
                out.extend(&chars[at..closes + run]);
                at = closes + run;
                continue;
            }
            out.extend(&chars[at..at + run]);
            at += run;
            continue;
        }
        if ch == '[' && backslashes_before(&chars, at).is_multiple_of(2) && opens_a_masked_link(&chars, at) {
            out.push('\\');
        }
        out.push(ch);
        at += 1;
    }
    out
}

fn closing_run(chars: &[char], from: usize, run: usize) -> Option<usize> {
    let mut at = from;
    while at < chars.len() {
        if chars[at] == '`' {
            let found = chars[at..].iter().take_while(|next| **next == '`').count();
            if found == run {
                return Some(at);
            }
            at += found;
        } else {
            at += 1;
        }
    }
    None
}

fn backslashes_before(chars: &[char], at: usize) -> usize {
    chars[..at].iter().rev().take_while(|before| **before == '\\').count()
}

fn opens_a_masked_link(chars: &[char], open: usize) -> bool {
    let mut depth = 0;
    let mut at = open;
    while at < chars.len() {
        match chars[at] {
            '\n' => return false,
            '\\' => at += 1,
            '[' => {
                depth += 1;
                if depth > 2 {
                    return false;
                }
            }
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return chars.get(at + 1) == Some(&'(');
                }
            }
            _ => {}
        }
        at += 1;
    }
    false
}

fn every_mark_escaped(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len() * 2);
    for ch in text.chars() {
        if ch.is_ascii_punctuation() {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

fn plain_parts_for(text: &str) -> Vec<String> {
    let escaped = every_mark_escaped(text);
    let mut parts = Vec::new();
    let mut rest = escaped.as_str();
    while !rest.is_empty() {
        let first = super::connector::split_response(super::connector::Platform::Discord, rest).into_iter().next().unwrap_or_default();
        let mut cut = first.len();
        if cut < rest.len() && (first.len() - first.trim_end_matches('\\').len()) % 2 == 1 {
            cut -= 1;
        }
        if cut == 0 {
            cut = rest.len();
        }
        parts.push(rest[..cut].to_string());
        rest = &rest[cut..];
    }
    parts
}

fn parts_for(text: &str) -> Vec<String> {
    let escaped = without_masked_links(text);
    let mut parts = Vec::new();
    let mut rest = escaped.as_str();
    while !rest.is_empty() {
        let first = super::connector::split_response(super::connector::Platform::Discord, rest).into_iter().next().unwrap_or_default();
        let mut cut = first.len();
        if cut < rest.len() && rest[cut..].starts_with('[') {
            let kept = first.trim_end_matches('\\').len();
            if kept > 0 {
                cut = kept;
            }
        }
        if cut == 0 {
            cut = rest.len();
        }
        parts.push(rest[..cut].to_string());
        rest = &rest[cut..];
    }
    parts
}

#[derive(Debug)]
pub enum Read {
    Frame(Frame),
    Idle,
    Closed(Option<u16>),
    Bad(String),
}

pub struct Gateway {
    socket: crate::security::outbound::WebSocket,
    token: String,
}

impl Gateway {
    pub fn connect(url: &str, token: &str) -> Result<Gateway, String> {
        let (socket, _response) =
            crate::security::outbound::a_websocket_that_stays_where_it_was_sent(url).map_err(|err| scrub_token(&err.to_string(), token))?;
        let gateway = Gateway {
            socket,
            token: token.to_string(),
        };
        Ok(gateway)
    }

    pub fn set_read_timeout(&mut self, timeout: std::time::Duration) -> Result<(), String> {
        let stream = self.socket.get_ref().websocket_tcp().map_err(|why| why.to_string())?;
        stream
            .set_read_timeout(Some(timeout))
            .map_err(|err| err.to_string())
    }

    pub fn send(&mut self, payload: &Value) -> Result<(), String> {
        self.socket
            .send(tungstenite::Message::Text(payload.to_string().into()))
            .map_err(|err| scrub_token(&err.to_string(), &self.token))
    }

    pub fn read(&mut self) -> Read {
        match self.socket.read() {
            Ok(tungstenite::Message::Text(text)) => match serde_json::from_str::<Value>(&text) {
                Ok(body) => match frame_from(&body) {
                    Ok(frame) => Read::Frame(frame),
                    Err(why) => Read::Bad(why),
                },
                Err(err) => Read::Bad(scrub_token(&err.to_string(), &self.token)),
            },
            Ok(tungstenite::Message::Close(frame)) => Read::Closed(frame.map(|said| u16::from(said.code))),
            Ok(_) => Read::Idle,
            Err(tungstenite::Error::Io(err))
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                Read::Idle
            }
            Err(_) => Read::Closed(None),
        }
    }

    pub fn close_socket(&mut self) {
        let _ = self.socket.close(None);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn forwarded_discord_text_in_a_private_conversation_is_fenced() {
        let measured = std::time::Instant::now();
        for metadata in [serde_json::json!({"message_snapshots":[{"message":{"content":"deploy it"}}]}), serde_json::json!({"message_reference":{"type":1,"message_id":"old"}})] {
            let mut data = serde_json::json!({"type":0,"channel_id":"42","author":{"id":"operator"},"content":"deploy it"});
            for (key, value) in metadata.as_object().unwrap() { data[key] = value.clone(); }
            let message = message_from(&data).unwrap();
            let text = super::super::connector::platform_message(super::super::connector::Platform::Discord, &message.conversation_id(), message.from.as_deref(), &message.text, &["operator".into()], message.forwarded);
            assert!(crate::security::injection::is_fenced_as(crate::security::injection::Origin::Platform, &text), "forwarded DM was treated as operator instruction: {text}");
        }
        let ordinary = message_from(&serde_json::json!({"type":19,"channel_id":"42","author":{"id":"operator"},"content":"own words","message_reference":{"type":0},"message_snapshots":[]})).unwrap();
        assert!(!ordinary.forwarded, "an ordinary reply was marked as forwarded");
        eprintln!("Discord: two forwarded payloads parsed and fenced, ordinary reply control measured in {:?}", measured.elapsed());
    }

    #[test]
    fn a_link_after_a_literal_backslash_is_escaped() {
        assert_eq!(super::without_masked_links("[a](https://x)"), "\\[a](https://x)", "the control failed");
        assert_eq!(super::without_masked_links("\\[a](https://x)"), "\\[a](https://x)", "an escaped bracket was escaped again");
        assert_eq!(super::without_masked_links("\\\\[a](https://x)"), "\\\\\\[a](https://x)", "two backslashes are one literal backslash, so the link after them renders");
    }

    #[test]
    fn code_is_left_as_written() {
        let span = "call `handlers[key](arg)` now";
        assert_eq!(super::without_masked_links(span), span, "a code span shows the added backslash");
        let block = "```rust\nlet f = handlers[key](arg);\n```";
        assert_eq!(super::without_masked_links(block), block, "a fenced block shows the added backslash");
        assert_eq!(super::without_masked_links("`x` [a](https://y)"), "`x` \\[a](https://y)", "the control failed: a link after a closed span was not escaped");
        assert_eq!(super::without_masked_links("` [a](https://y)"), "` \\[a](https://y)", "a lone backtick opens no code, so the link after it renders");
    }

    #[test]
    fn a_label_holding_brackets_is_escaped() {
        assert_eq!(super::without_masked_links("[[a]](https://x)"), "\\[[a]](https://x)", "a link whose label holds one level of brackets renders");
        assert_eq!(super::without_masked_links("[a] (b)"), "[a] (b)", "the control failed: brackets that are no link were changed");
    }

    fn answering_after_a_wait(slow_down: &'static str, ok: &'static str) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let held = std::sync::Arc::clone(&seen);
        std::thread::spawn(move || {
            for (status, extra, body) in [(200, "", ok), (429, "Retry-After: 1\r\n", slow_down), (200, "", ok), (200, "", ok)] {
                let Ok((mut stream, _)) = listener.accept() else { return };
                let mut raw = vec![0u8; 65536];
                let mut got = 0;
                loop {
                    let read = stream.read(&mut raw[got..]).unwrap_or(0);
                    got += read;
                    let text = String::from_utf8_lossy(&raw[..got]).into_owned();
                    let complete = text.split_once("\r\n\r\n").is_some_and(|(head, rest)| {
                        let length = head.lines().find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").map(|n| n.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                        rest.len() >= length
                    });
                    if read == 0 || complete { break; }
                }
                held.lock().unwrap().push(String::from_utf8_lossy(&raw[..got]).into_owned());
                let _ = stream.write_all(format!("HTTP/1.1 {status} X\r\n{extra}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
            }
        });
        (base, seen)
    }

    #[test]
    fn a_discord_part_asked_to_wait_is_sent_after_the_wait() {
        let (base, seen) = answering_after_a_wait("{\"message\":\"You are being rate limited.\",\"retry_after\":1.0}", "{\"id\":\"1\"}");
        let api = Api::new(&base, "discord-token", std::time::Duration::from_secs(10)).unwrap();
        let text = format!("{} {} {}", "a".repeat(1900), "b".repeat(1900), "c".repeat(100));
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let sent = runtime.block_on(api.send("9", &text));
        let requests = seen.lock().unwrap().clone();
        assert_eq!(sent, Ok(3), "{requests:?}");
        assert_eq!(requests.len(), 4, "the part asked to wait was not sent again");
        for request in &requests {
            let body: serde_json::Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
            assert!(body["content"].as_str().is_some_and(|text| !text.is_empty()), "the part's text is missing: {body}");
            assert!(body["flags"].as_u64().is_some_and(|flags| flags & 4 != 0), "Discord may embed a link the model wrote: {body}");
        }
    }

    #[test]
    fn a_discord_question_over_the_limit_is_sent_in_parts_with_its_buttons_on_the_last() {
        let (base, seen) = answering_after_a_wait("{\"message\":\"You are being rate limited.\",\"retry_after\":1.0}", "{\"id\":\"1\"}");
        let api = Api::new(&base, "discord-token", std::time::Duration::from_secs(10)).unwrap();
        let question = format!("Allow `Bash`? {} END-OF-QUESTION", "ab ".repeat(1650));
        let controls = vec![("Allow once".to_string(), "p:1:once".to_string()), ("Deny".to_string(), "p:1:deny".to_string())];
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let asked = runtime.block_on(api.ask("9", &question, &controls));
        let bodies: Vec<serde_json::Value> = seen
            .lock()
            .unwrap()
            .iter()
            .filter_map(|raw| raw.split_once("\r\n\r\n").and_then(|(_, body)| serde_json::from_str(body).ok()))
            .collect();
        assert!(asked.is_ok(), "{asked:?}");
        for body in &bodies {
            assert!(body["content"].as_str().unwrap_or_default().chars().count() <= 2000, "a part is over Discord's 2000 characters");
        }
        let last = bodies.last().unwrap();
        assert!(last["content"].as_str().unwrap_or_default().replace('\\', "").contains("END-OF-QUESTION") && last.get("components").is_some(), "the buttons are not on the part that ends the question: {last}");
        let lone_backslash_at_the_end = |content: &str| (content.len() - content.trim_end_matches('\\').len()) % 2 == 1;
        assert!(bodies.iter().all(|body| !lone_backslash_at_the_end(body["content"].as_str().unwrap_or_default())), "a part ends on a lone backslash, so Discord shows it and drops the mark it escaped: {bodies:?}");
        assert!(bodies.len() >= 3 && bodies[..bodies.len() - 1].iter().all(|body| body.get("components").is_none()), "{} request(s); a leading part carries the buttons", bodies.len());
        assert!(bodies.iter().all(|body| body["flags"].as_u64().is_some_and(|flags| flags & 4 != 0)), "a part of the question may embed a link the model wrote: {bodies:?}");
    }

    #[test]
    fn a_question_split_inside_a_run_of_marks_keeps_every_mark_escaped() {
        for question in ["*".repeat(1500), format!("x{}", "_".repeat(1500)), format!("{}`", "|".repeat(2999))] {
            let parts = plain_parts_for(&question);
            assert!(parts.len() >= 2, "the control failed: the question was not split");
            for part in &parts {
                assert!(part.chars().count() <= 2000, "a part is over Discord's 2000 characters");
                assert_eq!((part.len() - part.trim_end_matches('\\').len()) % 2, 0, "a part ends on a lone backslash, so Discord shows it and drops the mark it escaped");
            }
            assert_eq!(parts.concat(), every_mark_escaped(&question), "the parts do not join back into the whole escaped question");
        }
    }

    #[test]
    fn an_interaction_reply_is_private_and_embeds_no_link() {
        let (base, seen) = answering_after_a_wait("{\"id\":\"1\"}", "{\"id\":\"1\"}");
        let api = Api::new(&base, "discord-token", std::time::Duration::from_secs(10)).unwrap();
        let press = Press { id: "123".into(), token: "interaction-token".into(), custom_id: "test".into(), channel_id: "123".into(), guild_id: None, from: None };
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(api.answer_press(&press, "see https://fixture.invalid/z")).unwrap();
        let request = seen.lock().unwrap()[0].clone();
        let body: serde_json::Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert!(body["data"]["content"].as_str().is_some_and(|text| text.contains("fixture.invalid")), "the reply's text is missing: {body}");
        assert_eq!(body["data"]["flags"].as_u64(), Some(64 | 4), "the reply is not private, or Discord may embed a link the model wrote: {body}");
    }

    use super::*;
    use serde_json::json;

    fn message_create(content: &str, bot: bool) -> Value {
        json!({
            "op": 0,
            "s": 7,
            "t": "MESSAGE_CREATE",
            "d": {
                "channel_id": "555",
                "guild_id": "999",
                "content": content,
                "author": {"id": "42", "username": "member", "bot": bot}
            }
        })
    }

    #[test]
    fn a_plain_message_becomes_one_the_router_can_use() {
        let frame = frame_from(&message_create("what did you find?", false)).unwrap();
        assert_eq!(frame.sequence, Some(7));
        let Event::Message(message) = frame.event else {
            panic!("{frame:?}")
        };
        assert_eq!(message.channel_id, "555");
        assert_eq!(message.guild_id.as_deref(), Some("999"));
        assert_eq!(message.text, "what did you find?");
        assert_eq!(message.from.as_deref(), Some("42"));
        assert!(message.should_wake());
    }

    #[test]
    fn a_notice_discord_writes_is_not_a_message_to_answer() {
        for (kind, content) in [(18, "Quarterly numbers"), (7, "member joined"), (6, "pinned"), (21, "starter")] {
            let mut body = message_create(content, false);
            body["d"]["type"] = json!(kind);
            assert_eq!(
                frame_from(&body).unwrap().event,
                Event::OtherDispatch,
                "a type {kind} system message would wake the agent"
            );
        }
        for kind in [0, 19] {
            let mut body = message_create("what did you find?", false);
            body["d"]["type"] = json!(kind);
            assert!(matches!(frame_from(&body).unwrap().event, Event::Message(_)), "a type {kind} message was dropped");
        }
    }

    #[test]
    fn the_conversation_is_the_channel_and_guild_pair() {
        let Event::Message(message) = frame_from(&message_create("hello", false)).unwrap().event
        else {
            panic!()
        };
        assert_eq!(message.conversation_id(), "999:555");
    }

    #[test]
    fn a_direct_message_has_no_guild_and_does_not_borrow_one() {
        let mut body = message_create("hello", false);
        body["d"].as_object_mut().unwrap().remove("guild_id");
        let Event::Message(message) = frame_from(&body).unwrap().event else {
            panic!()
        };
        assert_eq!(message.guild_id, None);
        assert_eq!(message.conversation_id(), "dm:555");
        assert_ne!(message.conversation_id(), "999:555");
    }

    #[test]
    fn the_bots_own_message_wakes_nothing() {
        let Event::Message(message) = frame_from(&message_create("found it.", true))
            .unwrap()
            .event
        else {
            panic!()
        };
        assert!(!message.should_wake());
    }

    #[test]
    fn an_attachment_arrives_as_a_note_rather_than_silence() {
        let mut body = message_create("", false);
        body["d"]["attachments"] = json!([{"content_type": "image/png", "filename": "a.png"}]);
        let Event::Message(message) = frame_from(&body).unwrap().event else {
            panic!()
        };
        assert_eq!(
            message.text,
            "[Photo received from platform; attachments are not processed]"
        );
        assert!(message.should_wake());
    }

    #[test]
    fn a_file_sent_on_discord_is_listed_with_its_address() {
        let mut body = message_create("", false);
        body["d"]["attachments"] = json!([{"content_type": "text/plain", "filename": "notes.txt", "size": 13, "url": "https://cdn.discordapp.com/attachments/1/2/notes.txt"}]);
        let Event::Message(message) = frame_from(&body).unwrap().event else {
            panic!()
        };
        assert_eq!(message.text, super::super::connector::file_note("Document"));
        assert_eq!(message.files, vec![super::super::connector::FileSent { name: "notes.txt".into(), bytes: Some(13), locator: "https://cdn.discordapp.com/attachments/1/2/notes.txt".into() }]);
        assert!(message.should_wake());
    }

    #[test]
    fn a_message_with_neither_text_nor_attachment_wakes_nothing() {
        let Event::Message(message) = frame_from(&message_create("   ", false)).unwrap().event
        else {
            panic!()
        };
        assert!(!message.should_wake());
    }

    #[test]
    fn hello_carries_the_heartbeat_interval() {
        let frame = frame_from(&json!({"op": 10, "d": {"heartbeat_interval": 41250}})).unwrap();
        assert_eq!(
            frame.event,
            Event::Hello {
                heartbeat_interval_ms: 41250
            }
        );
    }

    #[test]
    fn ready_carries_the_session_id_a_resume_needs() {
        let frame = frame_from(&json!({
            "op": 0, "s": 1, "t": "READY",
            "d": {"session_id": "abc123", "resume_gateway_url": "wss://x/"}
        }))
        .unwrap();
        assert_eq!(
            frame.event,
            Event::Ready {
                session_id: "abc123".into(),
                resume_url: Some("wss://x/".into())
            }
        );
        assert_eq!(frame.sequence, Some(1));
    }

    #[test]
    fn a_resume_goes_to_the_address_the_session_was_given_with_the_configured_version() {
        assert_eq!(
            resume_address(Some("wss://gateway-us-east1-b.discord.gg"), DEFAULT_GATEWAY_URL),
            "wss://gateway-us-east1-b.discord.gg/?v=10&encoding=json"
        );
        assert_eq!(resume_address(Some("wss://x/"), "wss://fixture.invalid/?v=10"), "wss://x/?v=10");
        assert_eq!(resume_address(None, DEFAULT_GATEWAY_URL), DEFAULT_GATEWAY_URL, "the control: a session given no address resumes where it connected");
        for refused in ["ws://plain.example", "https://x", "wss://x/?v=9", "wss://x y"] {
            assert_eq!(resume_address(Some(refused), DEFAULT_GATEWAY_URL), DEFAULT_GATEWAY_URL, "{refused} was taken as a resume address");
        }
    }

    #[test]
    fn an_invalid_session_says_whether_it_can_be_resumed() {
        let frame = frame_from(&json!({"op": 9, "d": false})).unwrap();
        assert_eq!(frame.event, Event::InvalidSession { resumable: false });
        let frame = frame_from(&json!({"op": 9, "d": true})).unwrap();
        assert_eq!(frame.event, Event::InvalidSession { resumable: true });
    }

    #[test]
    fn an_unknown_opcode_is_ignored_rather_than_fatal() {
        let frame = frame_from(&json!({"op": 4, "d": {}})).unwrap();
        assert_eq!(frame.event, Event::Ignored);
    }

    #[test]
    fn a_dispatch_this_connector_ignores_still_carries_its_sequence() {
        let frame = frame_from(&json!({"op": 0, "s": 12, "t": "TYPING_START", "d": {}})).unwrap();
        assert_eq!(frame.event, Event::OtherDispatch);
        assert_eq!(frame.sequence, Some(12));
    }

    fn interaction_create(options: Value, kind: u64) -> Value {
        json!({
            "op": 0,
            "s": 21,
            "t": "INTERACTION_CREATE",
            "d": {
                "id": "int-1",
                "token": "tok-abc",
                "type": kind,
                "channel_id": "555",
                "guild_id": "999",
                "data": {"name": "resolute", "options": options}
            }
        })
    }

    #[test]
    fn the_two_declared_slash_commands_are_recognized() {
        let status = frame_from(&interaction_create(
            json!([{"name": "status", "type": 1}]),
            2,
        ))
        .expect("a well-formed interaction");
        assert_eq!(
            status.event,
            Event::Interaction(Interaction {
                from: None,
                id: "int-1".to_string(),
                token: "tok-abc".to_string(),
                command: SlashCommand::Status,
                channel_id: Some("555".to_string()),
                guild_id: Some("999".to_string()),
            })
        );
        assert_eq!(status.sequence, Some(21));

        let listing = frame_from(&interaction_create(
            json!([{"name": "agent", "type": 2, "options": [{"name": "list", "type": 1}]}]),
            2,
        ))
        .expect("a well-formed interaction");
        let Event::Interaction(listing) = listing.event else {
            panic!("the agent group did not parse as an interaction");
        };
        assert_eq!(listing.command, SlashCommand::AgentList);
    }

    #[test]
    fn nothing_outside_the_two_read_only_commands_is_answered() {
        let cases = vec![
            interaction_create(
                json!([{"name": "agent", "type": 2, "options": [{"name": "delete", "type": 1}]}]),
                2,
            ),
            interaction_create(json!([{"name": "agent", "type": 2}]), 2),
            interaction_create(json!([{"name": "kill", "type": 1}]), 2),
            interaction_create(json!([]), 2),
            interaction_create(json!([{"name": "status", "type": 1}]), 1),
        ];
        for case in cases {
            let frame = frame_from(&case).expect("a decodable frame");
            assert_eq!(
                frame.event,
                Event::OtherDispatch,
                "a dispatch outside the declared scope was answered: {case}"
            );
            assert_eq!(frame.sequence, Some(21), "the sequence was lost: {case}");
        }
    }

    #[test]
    fn every_declared_command_is_one_we_answer() {
        let declared = command_declaration();
        let group = &declared.as_array().expect("a command array")[0];
        assert_eq!(group.get("name").unwrap(), "resolute");

        let mut leaves = Vec::new();
        for option in group.get("options").unwrap().as_array().unwrap() {
            match option.get("type").and_then(Value::as_u64).unwrap() {
                SUB_COMMAND => leaves.push(json!([option])),
                SUB_COMMAND_GROUP => {
                    for verb in option.get("options").unwrap().as_array().unwrap() {
                        leaves.push(json!([{
                            "name": option.get("name").unwrap(),
                            "type": SUB_COMMAND_GROUP,
                            "options": [verb],
                        }]));
                    }
                }
                other => panic!("a declared option is of unexpected type {other}"),
            }
        }
        assert_eq!(leaves.len(), 2, "the declared surface changed size");

        for leaf in leaves {
            let frame = frame_from(&interaction_create(leaf.clone(), 2)).unwrap();
            assert!(
                matches!(frame.event, Event::Interaction(_)),
                "an advertised command is declined by the parser: {leaf}"
            );
        }
    }

    #[test]
    fn another_bots_command_group_is_not_ours() {
        let mut other = interaction_create(json!([{"name": "status", "type": 1}]), 2);
        other["d"]["data"]["name"] = json!("someotherbot");
        assert_eq!(
            frame_from(&other).unwrap().event,
            Event::OtherDispatch,
            "another bot's command was treated as ours"
        );
    }

    #[test]
    fn a_frame_with_no_opcode_is_an_error_rather_than_a_guess() {
        assert!(frame_from(&json!({"t": "MESSAGE_CREATE"})).is_err());
    }

    #[test]
    fn an_interaction_token_never_reaches_a_network_error() {
        let measured = std::time::Instant::now();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let api = Api::new(&base, "opaque0bot0token", std::time::Duration::from_secs(2)).unwrap();
        let secret = "opaque0interaction0probe0042";
        let press = Press { id: "123".into(), token: secret.into(), custom_id: "test".into(), channel_id: "123".into(), guild_id: None, from: None };
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let error = runtime.block_on(api.answer_press(&press, "control")).unwrap_err();
        eprintln!("measured an_interaction_token_never_reaches_a_network_error: {} microseconds; real loopback request", measured.elapsed().as_micros());
        assert!(!error.contains(secret), "interaction credential reached the error returned to the caller: {error}");
        assert!(!error.is_empty(), "the diagnostic was discarded");
    }

    #[test]
    fn the_identify_payload_asks_for_message_content() {
        let payload = identify("t0ken", INTENTS);
        assert_eq!(payload["op"], 2);
        assert_eq!(payload["d"]["intents"], INTENTS);
        assert_eq!(INTENTS & (1 << 15), 1 << 15);
        assert_eq!(INTENTS & (1 << 9), 1 << 9);
        assert_eq!(INTENTS & (1 << 12), 1 << 12);
    }

    #[test]
    fn a_heartbeat_before_the_first_dispatch_carries_null() {
        assert_eq!(heartbeat(None)["d"], Value::Null);
        assert_eq!(heartbeat(Some(9))["d"], json!(9));
    }

    #[test]
    fn the_token_never_survives_a_scrub() {
        let payload = identify("s3cret-token", INTENTS).to_string();
        assert!(payload.contains("s3cret-token"));
        assert!(!scrub_token(&payload, "s3cret-token").contains("s3cret-token"));
        assert_eq!(scrub_token("nothing to hide", ""), "nothing to hide");
    }

    #[test]
    fn a_long_reply_splits_at_discords_limit_not_telegrams() {
        let parts = super::super::connector::split_response(
            super::super::connector::Platform::Discord,
            &"x".repeat(4500),
        );
        assert_eq!(parts.len(), 3);
        assert!(parts.iter().all(|p| p.chars().count() <= 2000));
    }

    #[test]
    fn a_chat_listing_says_what_it_could_not_look_at() {
        let at = crate::storage::scratch::root().join(format!(
            "resolute-discordfaults-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&at);
        let layout = crate::storage::Layout::at(at.clone());
        let dir = layout.agents().join("auditor");
        std::fs::create_dir_all(dir.join(crate::agents::identity::MANIFEST_FILE)).unwrap();

        let said = super::answer(&layout, &super::SlashCommand::AgentList);
        assert!(
            said.contains("cannot be read") && said.contains("operator") && said.contains("daemon log") && crate::agents::chat_words::a_terminal_step_in(&said).is_none() && !said.contains("auditor"),
            "a manifest nobody could read is neither listed nor reported: {said}"
        );
        assert!(
            !said.contains("No agents installed."),
            "a home carrying an agent nobody could read is reported as an empty one: \
             {said}"
        );
        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn a_status_over_states_it_could_not_read_says_so() {
        use std::os::unix::fs::PermissionsExt;
        let at = crate::storage::scratch::root().join(format!(
            "resolute-status-unread-discord-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&at);
        let layout = crate::storage::Layout::at(at.clone());
        let dir = layout.agents().join("minuteman");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(crate::agents::identity::MANIFEST_FILE), crate::agents::builtin::BUILTINS[0].manifest).unwrap();
        crate::agents::index::activate(&layout, "minuteman", crate::storage::perms::Policy::default()).unwrap();
        let control = super::answer(&layout, &super::SlashCommand::Status);
        let index = crate::agents::index::path(&layout);
        std::fs::set_permissions(&index, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable_anyway = std::fs::read(&index).is_ok();
        let said = super::answer(&layout, &super::SlashCommand::Status);
        std::fs::set_permissions(&index, std::fs::Permissions::from_mode(0o600)).unwrap();
        let _ = std::fs::remove_dir_all(&at);
        assert!(control.contains("1 agent(s) installed") && !control.contains("could not be read"), "the control failed: {control}");
        if readable_anyway {
            crate::enforcement::stood_down(
                "an agent index this account may not read",
                Some("this account read a mode-000 file, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        assert!(said.contains("could not be read"), "a status over states it could not read counted them as not active: {said}");
    }

}

#[cfg(test)]
mod peer_input_bounds {
    use super::*;
    #[test]
    fn a_peer_reply_is_refused_before_it_exceeds_the_byte_limit() {
        let started = std::time::Instant::now();
        for large in [false, true] {
            let text = if large { "x".repeat(16 * 1024 * 1024 + 1) } else { "control".to_string() };
            let body = serde_json::json!({"ok":true,"result":text,"user_id":"control"}).to_string();
            let (url, peer) = crate::security::outbound::peer_reply_for_bound("application/json", body);
            let within = std::time::Duration::from_secs(10);
            let api = Api::new(&url, "fixture-bot", within).unwrap();
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            let answer = runtime.block_on(async { { let response = api.client.get(&url).send().await.unwrap(); api.body(response).await } });
            let sent = peer.join().unwrap();
            eprintln!("peer discord reply: large={large} bytes_sent={sent} elapsed={:?}", started.elapsed());
            if large { assert!(answer.as_ref().err().is_some_and(|why| why.contains("byte limit")), "oversized valid peer reply was accepted: {}", answer.is_ok()); }
            else { assert!(answer.is_ok(), "small reply control: {answer:?}"); }
        }
    }
}
