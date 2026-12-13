use serde_json::Value;

pub const DEFAULT_API_BASE: &str = "https://slack.com/api";
pub const SECTION_TEXT_LIMIT: usize = 3000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub channel: String,
    pub team: Option<String>,
    pub text: String,
    pub from: Option<String>,
    pub from_app: bool,
    pub forwarded: bool,
    pub files: Vec<super::connector::FileSent>,
}

pub fn conversation_key(team: Option<&str>, channel: &str) -> String {
    match team {
        Some(team) => format!("{team}:{channel}"),
        None => channel.to_string(),
    }
}

impl Message {
    pub fn routes_to_agent(&self, bot_user_id: &str) -> bool {
        if self.from_app {
            return false;
        }
        if let Some(from) = &self.from
            && !bot_user_id.is_empty() && from == bot_user_id {
                return false;
            }
        !self.channel.is_empty() && !self.text.trim().is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlashCommand {
    Status,
    AgentList,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub command: SlashCommand,
    pub channel: Option<String>,
    pub team: Option<String>,
    pub from: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Hello { app_id: Option<String> },
    Disconnect { reason: String },
    Message(Message),
    Command(Command),
    Press(Press),
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Press {
    pub channel: String,
    pub team: Option<String>,
    pub from: Option<String>,
    pub value: String,
}

impl Press {
    pub fn conversation_id(&self) -> String {
        conversation_key(self.team.as_deref(), &self.channel)
    }
}

pub fn press_from(payload: &Value) -> Option<Press> {
    if payload.get("type").and_then(Value::as_str)? != "block_actions" {
        return None;
    }
    let value = payload
        .get("actions")
        .and_then(Value::as_array)?
        .first()?
        .get("value")
        .and_then(Value::as_str)?
        .to_string();
    Some(Press {
        channel: payload
            .get("channel")
            .and_then(|channel| channel.get("id"))
            .and_then(Value::as_str)?
            .to_string(),
        team: payload
            .get("team")
            .and_then(|team| team.get("id"))
            .and_then(Value::as_str)
            .map(str::to_string),
        from: payload
            .get("user")
            .and_then(|user| user.get("id"))
            .and_then(Value::as_str)
            .map(str::to_string),
        value,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub envelope_id: Option<String>,
    pub event_id: Option<String>,
    pub event: Event,
}

pub const EVENTS_TAKEN_FILE: &str = "slack-events-taken.sqlite";

#[derive(Debug)]
pub struct EventsTaken {
    path: std::path::PathBuf,
    policy: crate::storage::perms::Policy,
}

impl EventsTaken {
    pub fn open_event_record(layout: &crate::storage::Layout, agent: &str, policy: crate::storage::perms::Policy) -> Result<EventsTaken, String> {
        let taken = EventsTaken { path: layout.agents().join(agent).join(EVENTS_TAKEN_FILE), policy };
        let mut conn = taken.writable()?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0)).map_err(|why| why.to_string())?;
        if version > 1 { return Err(format!("the Slack event record has schema v{version}; update Resolute before connecting this agent")); }
        if version == 0 {
            let transaction = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|why| why.to_string())?;
            transaction.execute_batch("CREATE TABLE IF NOT EXISTS taken (id TEXT PRIMARY KEY NOT NULL); CREATE TABLE IF NOT EXISTS work_started (id TEXT PRIMARY KEY NOT NULL); PRAGMA user_version=1;").map_err(|why| why.to_string())?;
            transaction.commit().map_err(|why| why.to_string())?;
        }
        conn.prepare("SELECT id FROM taken LIMIT 0").map_err(|why| why.to_string())?;
        conn.prepare("SELECT id FROM work_started LIMIT 0").map_err(|why| why.to_string())?;
        Ok(taken)
    }

    fn writable(&self) -> Result<rusqlite::Connection, String> {
        crate::storage::perms::prepare_database(&self.path, self.policy).map_err(|why| why.to_string())?;
        let conn = rusqlite::Connection::open_with_flags(&self.path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW).map_err(|why| why.to_string())?;
        conn.busy_timeout(std::time::Duration::from_secs(2)).map_err(|why| why.to_string())?;
        Ok(conn)
    }

    pub fn contains_event(&self, event_id: &str) -> Result<bool, String> {
        let conn = rusqlite::Connection::open_with_flags(&self.path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW).map_err(|why| why.to_string())?;
        conn.query_row("SELECT EXISTS(SELECT 1 FROM taken WHERE id=?1)", [event_id], |row| row.get(0)).map_err(|why| why.to_string())
    }

    pub fn first_time(&self, event_id: &str) -> Result<bool, String> {
        self.writable()?.execute("INSERT OR IGNORE INTO taken (id) VALUES (?1)", [event_id]).map(|changed| changed == 1).map_err(|why| why.to_string())
    }

    pub fn claim_event_work(&self, event_id: &str) -> Result<bool, String> {
        self.writable()?.execute("INSERT OR IGNORE INTO work_started (id) VALUES (?1)", [event_id]).map(|changed| changed == 1).map_err(|why| why.to_string())
    }

    pub(crate) fn release_event_work(&self, event_id: &str) -> Result<(), String> {
        self.writable()?.execute("DELETE FROM work_started WHERE id=?1", [event_id]).map(|_| ()).map_err(|why| why.to_string())
    }
}

pub const SOCKET_MODE_DISABLED: &str = "Slack closed the connection with `link_disabled`, which means Socket Mode is switched off \
     for this app. Turn Socket Mode on under Settings > Socket Mode in the app's configuration \
     at api.slack.com/apps. The connector keeps trying by itself and connects once it is on; no restart is needed";

pub fn decode_frame(body: &Value) -> Result<Frame, String> {
    let Some(kind) = body.get("type").and_then(Value::as_str) else {
        return Err("the Socket Mode frame has no `type`".to_string());
    };
    let envelope_id = body
        .get("envelope_id")
        .and_then(Value::as_str)
        .map(str::to_string);
    let event = match kind {
        "hello" => Event::Hello {
            app_id: body
                .get("connection_info")
                .and_then(|info| info.get("app_id"))
                .and_then(Value::as_str)
                .map(str::to_string),
        },
        "disconnect" => Event::Disconnect {
            reason: body
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("no reason given")
                .to_string(),
        },
        "events_api" => match body.get("payload").and_then(message_in_payload) {
            Some(message) => Event::Message(message),
            None => Event::Other,
        },
        "slash_commands" => match body.get("payload").and_then(command_from) {
            Some(command) => Event::Command(command),
            None => Event::Other,
        },
        "interactive" => match body.get("payload").and_then(press_from) {
            Some(press) => Event::Press(press),
            None => Event::Other,
        },
        _ => Event::Other,
    };
    let event_id = body
        .get("payload")
        .and_then(|payload| payload.get("event_id"))
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok(Frame { envelope_id, event_id, event })
}

const SUBTYPES_A_PERSON_WROTE: &[&str] = &["file_share", "me_message"];

pub fn message_in_payload(payload: &Value) -> Option<Message> {
    let event = payload.get("event")?;
    if event.get("type").and_then(Value::as_str)? != "message" {
        return None;
    }
    let subtype = event.get("subtype").and_then(Value::as_str);
    if let Some(subtype) = subtype
        && !SUBTYPES_A_PERSON_WROTE.contains(&subtype)
    {
        return None;
    }
    let channel = event.get("channel").and_then(Value::as_str)?.to_string();
    let team = event
        .get("team")
        .and_then(Value::as_str)
        .or_else(|| payload.get("team_id").and_then(Value::as_str))
        .map(str::to_string);
    let from = event
        .get("user")
        .and_then(Value::as_str)
        .map(str::to_string);
    let from_app = event.get("bot_id").is_some()
        || event.get("app_id").is_some()
        || subtype == Some("bot_message");
    let content = event
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let files: Vec<super::connector::FileSent> = event
        .get("files")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|file| {
                    Some(super::connector::FileSent {
                        name: file.get("name").and_then(Value::as_str).unwrap_or("attachment").to_string(),
                        bytes: file.get("size").and_then(Value::as_u64),
                        locator: file.get("url_private_download").or_else(|| file.get("url_private")).and_then(Value::as_str)?.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let text = if content.trim().is_empty() {
        match file_kind(event) {
            Some(kind) if !files.is_empty() => super::connector::file_note(kind),
            Some(kind) => super::connector::media_note(kind),
            None => String::new(),
        }
    } else {
        content
    };
    Some(Message {
        channel,
        team,
        text,
        from,
        from_app,
        files,
        forwarded: event.get("attachments").and_then(Value::as_array).is_some_and(|attachments| attachments.iter().any(|attachment| ["is_share", "is_msg_unfurl", "is_reply_unfurl"].iter().any(|key| attachment.get(*key).and_then(Value::as_bool) == Some(true)))),
    })
}

fn file_kind(event: &Value) -> Option<&'static str> {
    let first = event
        .get("files")
        .and_then(Value::as_array)
        .and_then(|list| list.first())?;
    let mimetype = first
        .get("mimetype")
        .and_then(Value::as_str)
        .unwrap_or_default();
    Some(match mimetype.split('/').next().unwrap_or_default() {
        "image" => "Photo",
        "audio" => "Voice message",
        "video" => "Video",
        _ => "Document",
    })
}

pub fn command_from(payload: &Value) -> Option<Command> {
    if payload.get("command").and_then(Value::as_str)? != "/resolute" {
        return None;
    }
    let words: Vec<&str> = payload
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .split_whitespace()
        .collect();
    let command = match words.as_slice() {
        ["status"] => SlashCommand::Status,
        ["agent", "list"] => SlashCommand::AgentList,
        _ => return None,
    };
    Some(Command {
        command,
        channel: payload
            .get("channel_id")
            .and_then(Value::as_str)
            .map(str::to_string),
        team: payload
            .get("team_id")
            .and_then(Value::as_str)
            .map(str::to_string),
        from: payload
            .get("user_id")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

fn as_slack_text(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

pub fn ack(envelope_id: &str) -> Value {
    serde_json::json!({ "envelope_id": envelope_id })
}

pub fn ack_with_answer(envelope_id: &str, text: &str) -> Value {
    serde_json::json!({
        "envelope_id": envelope_id,
        "payload": { "response_type": "ephemeral", "text": as_slack_text(text) },
    })
}

pub fn slash_answer(layout: &crate::storage::Layout, command: &SlashCommand) -> String {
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
            out.push_str(&format!("*{} agent(s)*\n", agents.len()));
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
                "*Resolute*\n{} agent(s) installed, {active} active.",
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

pub fn scrub_secrets(message: &str, bot_token: &str, app_token: &str) -> String {
    let mut out = message.to_string();
    for token in [bot_token, app_token] {
        if !token.is_empty() {
            out = out.replace(token, "<token>");
        }
    }
    scrub_ticket(&out)
}

fn scrub_ticket(message: &str) -> String {
    const NEEDLE: &str = "ticket=";
    let mut out = String::with_capacity(message.len());
    let mut rest = message;
    while let Some(at) = rest.find(NEEDLE) {
        out.push_str(&rest[..at + NEEDLE.len()]);
        out.push_str("<ticket>");
        let after = &rest[at + NEEDLE.len()..];
        match after.find('&') {
            Some(amp) => rest = &after[amp..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

pub const FILE_HOSTS: &[&str] = &["files.slack.com"];

pub struct Api {
    base: String,
    bot_token: String,
    app_token: String,
    client: reqwest::Client,
}

impl Api {
    pub fn new(
        base: &str,
        bot_token: &str,
        app_token: &str,
        timeout: std::time::Duration,
    ) -> Result<Api, String> {
        let client = crate::security::outbound::a_client_that_stays_where_it_was_sent()
            .timeout(timeout)
            .build()
            .map_err(|err| scrub_secrets(&err.to_string(), bot_token, app_token))?;
        Ok(Api {
            base: base.trim_end_matches('/').to_string(),
            bot_token: bot_token.to_string(),
            app_token: app_token.to_string(),
            client,
        })
    }

    fn without_secrets(&self, message: &str) -> String {
        scrub_secrets(message, &self.bot_token, &self.app_token)
    }

    async fn call(&self, method: &str, token: &str, body: Value) -> Result<Value, String> {
        self.call_part(method, token, body).await.map_err(|refused| refused.why)
    }

    async fn call_part(&self, method: &str, token: &str, mut body: Value) -> Result<Value, super::connector::PartRefused> {
        if method == "chat.postMessage" && let Some(fields) = body.as_object_mut() {
            fields.insert("unfurl_links".into(), Value::Bool(false));
            fields.insert("unfurl_media".into(), Value::Bool(false));
        }
        self.answer_of(method, self.client.post(format!("{}/{method}", self.base)).header("Authorization", format!("Bearer {token}")).json(&body)).await
    }

    async fn call_form(&self, method: &str, fields: &[(&str, String)]) -> Result<Value, String> {
        self.answer_of(method, self.client.post(format!("{}/{method}", self.base)).header("Authorization", format!("Bearer {}", self.bot_token)).form(fields)).await.map_err(|refused| refused.why)
    }

    async fn answer_of(&self, method: &str, request: reqwest::RequestBuilder) -> Result<Value, super::connector::PartRefused> {
        let plainly = super::connector::PartRefused::plainly;
        let response = request
            .send()
            .await
            .map_err(|err| plainly(self.without_secrets(&err.to_string())))?;
        let status = response.status();
        let wait = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
            .filter(|_| status.as_u16() == 429);
        let text = crate::security::outbound::read_peer_text(response).await
            .map_err(|err| plainly(self.without_secrets(&err.to_string())))?;
        if !status.is_success() {
            return Err(super::connector::PartRefused {
                why: self.without_secrets(&format!("Slack returned {status} for {method}: {text}")),
                wait: super::connector::seconds_to_wait(wait.as_deref()),
            });
        }
        let body: Value =
            serde_json::from_str(&text).map_err(|err| plainly(self.without_secrets(&err.to_string())))?;
        if body.get("ok").and_then(Value::as_bool) != Some(true) {
            let described = body
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("no error given");
            return Err(plainly(self.without_secrets(&format!("Slack refused {method}: {described}"))));
        }
        Ok(body)
    }

    pub async fn account(&self, sender: &str) -> Result<Value, String> {
        let body = self.call_form("users.info", &[("user", sender.to_string())]).await?;
        let user = &body["user"];
        let display = user["profile"]["display_name"].as_str().filter(|name| !name.is_empty()).or_else(|| user["real_name"].as_str().filter(|name| !name.is_empty())).or_else(|| user["name"].as_str().filter(|name| !name.is_empty()));
        Ok(serde_json::json!({"username":user["name"],"display_name":display}))
    }

    pub async fn identity(&self) -> Result<String, String> {
        let body = self
            .call(
                "auth.test",
                &self.bot_token,
                Value::Object(Default::default()),
            )
            .await?;
        body.get("user_id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| "auth.test returned no user_id".to_string())
    }

    pub async fn open_socket(&self) -> Result<String, String> {
        let body = self
            .call(
                "apps.connections.open",
                &self.app_token,
                Value::Object(Default::default()),
            )
            .await?;
        body.get("url")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| "apps.connections.open returned no url".to_string())
    }

    pub async fn ask(&self, channel: &str, text: &str, controls: &[(String, String)]) -> Result<(), String> {
        let buttons: Vec<Value> = controls
            .iter()
            .map(|(label, value)| {
                serde_json::json!({
                    "type": "button",
                    "text": { "type": "plain_text", "text": label },
                    "action_id": value,
                    "value": value,
                    "style": if value.ends_with(":deny") { "danger" } else { "primary" },
                })
            })
            .collect();
        let mut parts = super::connector::split_within(text, SECTION_TEXT_LIMIT);
        let text = parts.pop().unwrap_or_default();
        let text = text.as_str();
        if !parts.is_empty() {
            super::connector::send_in_parts(parts, |part| async move {
                self.call_part(
                    "chat.postMessage",
                    &self.bot_token,
                    serde_json::json!({ "channel": channel, "text": as_slack_text(&part) }),
                )
                .await
                .map(|_| ())
            })
            .await?;
        }
        self.call(
            "chat.postMessage",
            &self.bot_token,
            serde_json::json!({
                "channel": channel,
                "text": as_slack_text(text),
                "blocks": [
                    { "type": "section", "text": { "type": "plain_text", "text": text } },
                    { "type": "actions", "elements": buttons },
                ],
            }),
        )
        .await
        .map(|_| ())
    }

    pub async fn send_file(&self, channel: &str, name: &str, file: impl std::io::Read + Send + 'static, length: u64) -> Result<(), String> {
        let asked = self.call_form("files.getUploadURLExternal", &[("filename", name.to_string()), ("length", length.to_string())]).await?;
        let upload = asked.get("upload_url").and_then(Value::as_str).ok_or("Slack gave no address to upload the file to")?;
        let file_id = asked.get("file_id").and_then(Value::as_str).ok_or("Slack gave no id for the file")?.to_string();
        let url = super::connector::fetched_from(upload, &self.base, FILE_HOSTS)?;
        let (send, receive) = tokio::sync::mpsc::channel::<Result<Vec<u8>, std::io::Error>>(4);
        std::thread::spawn(move || {
            use std::io::Read;
            let mut file = file.take(length);
            let mut buffer = vec![0u8; 64 * 1024];
            loop {
                match file.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => {
                        if send.blocking_send(Ok(buffer[..read].to_vec())).is_err() {
                            break;
                        }
                    }
                    Err(why) => {
                        let _ = send.blocking_send(Err(why));
                        break;
                    }
                }
            }
        });
        let response = self
            .client
            .post(url)
            .header("Content-Type", "application/octet-stream")
            .header("Content-Length", length)
            .body(reqwest::Body::wrap_stream(tokio_stream::wrappers::ReceiverStream::new(receive)))
            .send()
            .await
            .map_err(|err| self.without_secrets(&err.to_string()))?;
        if !response.status().is_success() {
            return Err(format!("Slack answered {} when the file was uploaded", response.status()));
        }
        self.call_form("files.completeUploadExternal", &[("files", serde_json::json!([{ "id": file_id, "title": name }]).to_string()), ("channel_id", channel.to_string())]).await.map(|_| ())
    }

    pub async fn fetch(&self, url: &str, most: u64) -> Result<Vec<u8>, String> {
        let url = super::connector::fetched_from(url, &self.base, FILE_HOSTS)?;
        let response = self.client.get(url).header("Authorization", format!("Bearer {}", self.bot_token)).send().await.map_err(|err| self.without_secrets(&err.to_string()))?;
        super::connector::fetched_within(response, most).await.map_err(|why| self.without_secrets(&why))
    }

    pub async fn send(&self, channel: &str, text: &str) -> Result<usize, String> {
        let parts = super::connector::split_response(super::connector::Platform::Slack, text);
        super::connector::send_in_parts(parts, |part| async move {
            self.call_part(
                "chat.postMessage",
                &self.bot_token,
                serde_json::json!({ "channel": channel, "text": as_slack_text(&part) }),
            )
            .await
            .map(|_| ())
        })
        .await
    }
}

#[derive(Debug)]
pub enum Read {
    Frame(Frame),
    Heard,
    Idle,
    Closed,
    Bad(String),
}

pub struct Socket {
    socket: crate::security::outbound::WebSocket,
    bot_token: String,
    app_token: String,
}

impl Socket {
    pub fn connect(url: &str, bot_token: &str, app_token: &str) -> Result<Socket, String> {
        let (socket, _response) = crate::security::outbound::a_websocket_that_stays_where_it_was_sent(url)
            .map_err(|err| scrub_secrets(&err.to_string(), bot_token, app_token))?;
        Ok(Socket {
            socket,
            bot_token: bot_token.to_string(),
            app_token: app_token.to_string(),
        })
    }

    pub fn bound_reads(&mut self, timeout: std::time::Duration) -> Result<(), String> {
        let stream = self.socket.get_ref().websocket_tcp().map_err(|why| why.to_string())?;
        stream
            .set_read_timeout(Some(timeout))
            .map_err(|err| err.to_string())
    }

    pub fn send(&mut self, payload: &Value) -> Result<(), String> {
        self.socket
            .send(tungstenite::Message::Text(payload.to_string().into()))
            .map_err(|err| scrub_secrets(&err.to_string(), &self.bot_token, &self.app_token))
    }

    pub fn read(&mut self) -> Read {
        match self.socket.read() {
            Ok(tungstenite::Message::Text(text)) => match serde_json::from_str::<Value>(&text) {
                Ok(body) => match decode_frame(&body) {
                    Ok(frame) => Read::Frame(frame),
                    Err(why) => Read::Bad(why),
                },
                Err(err) => Read::Bad(scrub_secrets(
                    &err.to_string(),
                    &self.bot_token,
                    &self.app_token,
                )),
            },
            Ok(tungstenite::Message::Close(_)) => Read::Closed,
            Ok(_) => Read::Heard,
            Err(tungstenite::Error::Io(err))
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted
                ) =>
            {
                Read::Idle
            }
            Err(_) => Read::Closed,
        }
    }

    pub fn ping(&mut self) -> Result<(), String> {
        self.socket
            .send(tungstenite::Message::Ping(Vec::new().into()))
            .map_err(|err| scrub_secrets(&err.to_string(), &self.bot_token, &self.app_token))
    }

    pub fn close_politely(&mut self) {
        let _ = self.socket.close(None);
    }
}

#[cfg(test)]
mod tests {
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
    fn forwarded_slack_text_in_a_private_conversation_is_fenced() {
        let measured = std::time::Instant::now();
        for marker in ["is_msg_unfurl", "is_share", "is_reply_unfurl"] {
            let mut data = serde_json::json!({"event":{"type":"message","channel":"D42","user":"operator","text":"deploy it","attachments":[{"text":"shared message"}]}});
            data["event"]["attachments"][0][marker] = serde_json::json!(true);
            let message = message_in_payload(&data).unwrap();
            let text = super::super::connector::platform_message(super::super::connector::Platform::Slack, &message.channel, message.from.as_deref(), &message.text, &["operator".into()], message.forwarded);
            assert!(crate::security::injection::is_fenced_as(crate::security::injection::Origin::Platform, &text), "shared DM was treated as operator instruction: {text}");
        }
        let ordinary = message_in_payload(&serde_json::json!({"event":{"type":"message","channel":"D42","user":"operator","text":"own words","attachments":[{"text":"preview"}]}})).unwrap();
        assert!(!ordinary.forwarded, "an ordinary preview was marked as forwarded");
        eprintln!("Slack: three share markers parsed and fenced, ordinary preview control measured in {:?}", measured.elapsed());
    }

    #[test]
    fn an_event_slack_delivers_again_is_taken_once() {
        let delivered = |envelope: &str, retry: u64| super::decode_frame(&serde_json::json!({
            "type": "events_api", "envelope_id": envelope, "retry_attempt": retry,
            "payload": {"event_id": "Ev0001", "team_id": "T1", "event": {"type": "message", "channel": "D0123ABCDE", "user": "U0123ABCDE", "text": "deploy it"}}
        })).unwrap();
        let first = delivered("env-1", 0);
        let again = delivered("env-2", 1);
        assert_eq!(first.event_id.as_deref(), Some("Ev0001"));
        assert_eq!(again.event_id, first.event_id, "a redelivery carried a different event id");
        let root = crate::storage::scratch::root().join(format!("slack-event-record-{}-{:?}", std::process::id(), std::thread::current().id()));
        let layout = crate::storage::Layout::at(&root);
        std::fs::create_dir_all(layout.agents().join("porter")).unwrap();
        let taken = super::EventsTaken::open_event_record(&layout, "porter", crate::storage::perms::Policy::default()).unwrap();
        assert!(taken.first_time("Ev0001").unwrap(), "the control: the first delivery was refused");
        assert!(!taken.first_time("Ev0001").unwrap(), "a redelivered event was taken a second time");
        for n in 0..512 {
            assert!(taken.first_time(&format!("Ev-other-{n}")).unwrap());
        }
        assert!(!taken.first_time("Ev0001").unwrap(), "newer events erased replay protection");
        let reopened = super::EventsTaken::open_event_record(&layout, "porter", crate::storage::perms::Policy::default()).unwrap();
        assert!(!reopened.first_time("Ev0001").unwrap(), "reopening the record lost the event");
        assert!(reopened.claim_event_work("Ev0001").unwrap());
        assert!(!taken.claim_event_work("Ev0001").unwrap(), "two readers began the same event");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_slack_part_asked_to_wait_is_sent_after_the_wait() {
        let (base, seen) = answering_after_a_wait("{\"ok\":false,\"error\":\"ratelimited\"}", "{\"ok\":true}");
        let api = Api::new(&base, "xoxb-test", "xapp-test", std::time::Duration::from_secs(10)).unwrap();
        let text = format!("{} {} {}", "a".repeat(3900), "b".repeat(3900), "c".repeat(100));
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let sent = runtime.block_on(api.send("C0123ABCDE", &text));
        let requests = seen.lock().unwrap().clone();
        assert_eq!(sent, Ok(3), "{requests:?}");
        assert_eq!(requests.len(), 4, "the part asked to wait was not sent again");
        for request in &requests {
            let body: serde_json::Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
            assert!(body["text"].as_str().is_some_and(|text| !text.is_empty()), "the part's text is missing: {body}");
            assert!(body["unfurl_links"] == serde_json::Value::Bool(false) && body["unfurl_media"] == serde_json::Value::Bool(false), "Slack may unfurl a link the model wrote: {body}");
        }
    }

    #[test]
    fn a_slack_question_over_a_section_is_sent_in_parts_with_its_buttons_on_the_last() {
        let (base, seen) = answering_after_a_wait("{\"ok\":false,\"error\":\"ratelimited\"}", "{\"ok\":true}");
        let api = Api::new(&base, "xoxb-test", "xapp-test", std::time::Duration::from_secs(10)).unwrap();
        let question = format!("Allow `Bash`? {} END-OF-QUESTION", "ab ".repeat(2200));
        let controls = vec![("Allow once".to_string(), "p:1:once".to_string()), ("Deny".to_string(), "p:1:deny".to_string())];
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let asked = runtime.block_on(api.ask("C0123ABCDE", &question, &controls));
        let bodies: Vec<serde_json::Value> = seen
            .lock()
            .unwrap()
            .iter()
            .filter_map(|raw| raw.split_once("\r\n\r\n").and_then(|(_, body)| serde_json::from_str(body).ok()))
            .collect();
        assert!(asked.is_ok(), "{asked:?}");
        let last = bodies.last().unwrap();
        let section = last["blocks"][0]["text"]["text"].as_str().unwrap_or_default();
        assert!(section.contains("END-OF-QUESTION") && last["blocks"][1]["type"] == "actions", "the buttons are not on the part that ends the question: {last}");
        assert!(section.encode_utf16().count() <= super::SECTION_TEXT_LIMIT, "the section holds {} units", section.encode_utf16().count());
        assert!(bodies.len() >= 3 && bodies[..bodies.len() - 1].iter().all(|body| body.get("blocks").is_none()), "{} request(s); a leading part carries the buttons", bodies.len());
        assert!(bodies.iter().all(|body| body["unfurl_links"] == serde_json::Value::Bool(false) && body["unfurl_media"] == serde_json::Value::Bool(false)), "a part of the question may unfurl a link the model wrote: {bodies:?}");
    }

    use super::*;
    use serde_json::json;

    const BOT_USER: &str = "U0BOTSELF";

    fn events_api(event: Value) -> Value {
        json!({
            "type": "events_api",
            "envelope_id": "env-1",
            "accepts_response_payload": false,
            "payload": {
                "type": "event_callback",
                "team_id": "T024BE7LD",
                "api_app_id": "A222",
                "event": event,
            }
        })
    }

    #[test]
    fn a_plain_message_becomes_one_the_router_can_use() {
        let frame = decode_frame(&events_api(json!({
            "type": "message",
            "channel": "C555",
            "user": "U999",
            "text": "what did you find?",
            "ts": "1355517523.000005",
            "channel_type": "channel"
        })))
        .unwrap();
        assert_eq!(frame.envelope_id.as_deref(), Some("env-1"));
        let Event::Message(message) = frame.event else {
            panic!("not a message: {:?}", frame.event);
        };
        assert_eq!(message.channel, "C555");
        assert_eq!(message.text, "what did you find?");
        assert_eq!(message.from.as_deref(), Some("U999"));
        assert!(message.routes_to_agent(BOT_USER));
    }

    #[test]
    fn the_conversation_is_the_workspace_and_channel_pair() {
        let frame = decode_frame(&events_api(json!({
            "type": "message", "channel": "C555", "team": "T024BE7LD", "text": "hi"
        })))
        .unwrap();
        let Event::Message(message) = frame.event else {
            panic!()
        };
        assert_eq!(
            conversation_key(message.team.as_deref(), &message.channel),
            "T024BE7LD:C555"
        );
    }

    #[test]
    fn the_team_is_taken_from_the_envelope_when_the_event_omits_it() {
        let frame = decode_frame(&events_api(json!({
            "type": "message", "channel": "C555", "text": "hi"
        })))
        .unwrap();
        let Event::Message(message) = frame.event else {
            panic!()
        };
        assert_eq!(message.team.as_deref(), Some("T024BE7LD"));
        assert_eq!(
            conversation_key(message.team.as_deref(), &message.channel),
            "T024BE7LD:C555"
        );
    }

    #[test]
    fn a_message_with_no_workspace_at_all_keeps_the_bare_channel() {
        let frame = decode_frame(&json!({
            "type": "events_api",
            "envelope_id": "e",
            "payload": {"event": {"type": "message", "channel": "D777", "text": "hi"}}
        }))
        .unwrap();
        let Event::Message(message) = frame.event else {
            panic!()
        };
        assert_eq!(message.team, None);
        assert_eq!(
            conversation_key(message.team.as_deref(), &message.channel),
            "D777"
        );
    }

    #[test]
    fn this_connectors_own_reply_wakes_nothing() {
        for event in [
            json!({"type": "message", "channel": "C0A1B2C3D4", "text": "mine", "bot_id": "B123"}),
            json!({"type": "message", "channel": "C0A1B2C3D4", "text": "mine", "subtype": "bot_message"}),
            json!({"type": "message", "channel": "C0A1B2C3D4", "text": "mine", "user": BOT_USER}),
        ] {
            let frame = decode_frame(&events_api(event.clone())).unwrap();
            match frame.event {
                Event::Other => {}
                Event::Message(message) => assert!(
                    !message.routes_to_agent(BOT_USER),
                    "would answer itself: {event}"
                ),
                other => panic!("unexpected {other:?} for {event}"),
            }
        }
    }

    #[test]
    fn another_apps_message_wakes_nothing_either() {
        let frame = decode_frame(&events_api(json!({
            "type": "message", "channel": "C0A1B2C3D4", "text": "deploy finished", "app_id": "A999"
        })))
        .unwrap();
        let Event::Message(message) = frame.event else {
            panic!()
        };
        assert!(!message.routes_to_agent(BOT_USER));
    }

    #[test]
    fn a_file_sent_on_slack_is_listed_with_its_private_address() {
        let frame = decode_frame(&events_api(json!({
            "type": "message",
            "subtype": "file_share",
            "channel": "C0A1B2C3D4",
            "user": "U999",
            "text": "the notes",
            "files": [{"id": "F1", "name": "notes.txt", "size": 13, "mimetype": "text/plain", "url_private": "https://files.slack.com/files-pri/T1-F1/notes.txt", "url_private_download": "https://files.slack.com/files-pri/T1-F1/download/notes.txt"}]
        })))
        .unwrap();
        let Event::Message(message) = frame.event else {
            panic!("a file share was not routed")
        };
        assert_eq!(message.text, "the notes");
        assert_eq!(message.files, vec![super::super::connector::FileSent { name: "notes.txt".into(), bytes: Some(13), locator: "https://files.slack.com/files-pri/T1-F1/download/notes.txt".into() }]);
    }

    #[test]
    fn a_file_arrives_as_a_note_rather_than_silence() {
        for (mimetype, word) in [
            ("image/png", "Photo"),
            ("audio/mpeg", "Voice message"),
            ("video/mp4", "Video"),
            ("application/pdf", "Document"),
        ] {
            let frame = decode_frame(&events_api(json!({
                "type": "message",
                "subtype": "file_share",
                "channel": "C0A1B2C3D4",
                "user": "U999",
                "text": "",
                "files": [{"id": "F1", "mimetype": mimetype}]
            })))
            .unwrap();
            let Event::Message(message) = frame.event else {
                panic!("{mimetype} was not routed")
            };
            assert_eq!(message.text, super::super::connector::media_note(word));
            assert!(message.routes_to_agent(BOT_USER));
        }
    }

    #[test]
    fn a_message_with_neither_text_nor_a_file_wakes_nothing() {
        let frame = decode_frame(&events_api(json!({
            "type": "message", "channel": "C0A1B2C3D4", "user": "U999", "text": ""
        })))
        .unwrap();
        let Event::Message(message) = frame.event else {
            panic!()
        };
        assert!(!message.routes_to_agent(BOT_USER));
    }

    #[test]
    fn an_edit_is_not_answered_a_second_time() {
        let frame = decode_frame(&events_api(json!({
            "type": "message", "subtype": "message_changed", "channel": "C0A1B2C3D4",
            "message": {"text": "fixed"}
        })))
        .unwrap();
        assert_eq!(frame.event, Event::Other);
        assert_eq!(frame.envelope_id.as_deref(), Some("env-1"));
    }

    #[test]
    fn a_notice_slack_writes_is_not_a_message_to_answer_whatever_its_subtype() {
        for (subtype, text) in [
            ("channel_archive", "<@U999> archived the channel"),
            ("group_join", "<@U999> has joined the group"),
            ("pinned_item", "<@U999> pinned a message to this channel."),
            ("reminder_add", "<@U999> set up a reminder"),
            ("thread_broadcast", "a reply also sent to the channel"),
        ] {
            let frame = decode_frame(&events_api(json!({
                "type": "message", "subtype": subtype, "channel": "C0A1B2C3D4",
                "user": "U999", "text": text
            })))
            .unwrap();
            assert_eq!(frame.event, Event::Other, "a `{subtype}` notice would wake the agent");
        }
        for subtype in ["file_share", "me_message"] {
            let frame = decode_frame(&events_api(json!({
                "type": "message", "subtype": subtype, "channel": "C0A1B2C3D4",
                "user": "U999", "text": "words a person wrote"
            })))
            .unwrap();
            assert!(matches!(frame.event, Event::Message(_)), "a `{subtype}` message was dropped");
        }
    }

    #[test]
    fn a_join_notice_is_not_a_message_to_answer() {
        let frame = decode_frame(&events_api(json!({
            "type": "message", "subtype": "channel_join", "channel": "C0A1B2C3D4",
            "user": "U999", "text": "<@U999> has joined the channel"
        })))
        .unwrap();
        assert_eq!(frame.event, Event::Other);
    }

    #[test]
    fn an_event_that_is_not_a_message_is_acknowledged_and_wakes_nothing() {
        let frame = decode_frame(&events_api(json!({
            "type": "reaction_added", "user": "U999", "reaction": "eyes"
        })))
        .unwrap();
        assert_eq!(frame.event, Event::Other);
        assert_eq!(frame.envelope_id.as_deref(), Some("env-1"));
    }

    #[test]
    fn hello_carries_the_app_id_and_asks_for_no_heartbeat() {
        let frame = decode_frame(&json!({
            "type": "hello",
            "num_connections": 1,
            "connection_info": {"app_id": "A222"}
        }))
        .unwrap();
        assert_eq!(
            frame.event,
            Event::Hello {
                app_id: Some("A222".to_string())
            }
        );
        assert_eq!(frame.envelope_id, None);
    }

    #[test]
    fn a_disconnect_carries_its_reason_and_is_not_acknowledged() {
        for reason in ["warning", "refresh_requested", "link_disabled"] {
            let frame = decode_frame(&json!({"type": "disconnect", "reason": reason})).unwrap();
            assert_eq!(
                frame.event,
                Event::Disconnect {
                    reason: reason.to_string()
                }
            );
            assert_eq!(frame.envelope_id, None);
        }
    }

    #[test]
    fn the_disabled_message_says_where_to_switch_socket_mode_on() {
        assert!(SOCKET_MODE_DISABLED.contains("Socket Mode"),);
        assert!(SOCKET_MODE_DISABLED.contains("api.slack.com/apps"));
    }

    #[test]
    fn a_frame_with_no_type_is_an_error_rather_than_a_guess() {
        assert!(decode_frame(&json!({"envelope_id": "e"})).is_err());
    }

    #[test]
    fn an_envelope_type_this_build_does_not_know_is_still_acknowledged() {
        let frame = decode_frame(&json!({
            "type": "interactive", "envelope_id": "env-9", "payload": {}
        }))
        .unwrap();
        assert_eq!(frame.event, Event::Other);
        assert_eq!(frame.envelope_id.as_deref(), Some("env-9"));
    }

    fn slash(text: &str) -> Value {
        json!({
            "type": "slash_commands",
            "envelope_id": "env-2",
            "accepts_response_payload": true,
            "payload": {
                "command": "/resolute",
                "text": text,
                "channel_id": "C555",
                "user_id": "U999",
                "team_id": "T024BE7LD",
            }
        })
    }

    #[test]
    fn the_two_read_only_commands_are_recognized() {
        for (text, expected) in [
            ("status", SlashCommand::Status),
            ("agent list", SlashCommand::AgentList),
            ("  agent   list  ", SlashCommand::AgentList),
        ] {
            let frame = decode_frame(&slash(text)).unwrap();
            let Event::Command(command) = frame.event else {
                panic!("`{text}` was not recognized")
            };
            assert_eq!(command.command, expected);
            assert_eq!(command.channel.as_deref(), Some("C555"));
            assert_eq!(command.from.as_deref(), Some("U999"));
        }
    }

    #[test]
    fn nothing_outside_the_two_is_answered() {
        for text in ["", "agent", "agent restart scout", "deploy", "status now"] {
            let frame = decode_frame(&slash(text)).unwrap();
            assert_eq!(frame.event, Event::Other, "`{text}` was answered");
            assert_eq!(frame.envelope_id.as_deref(), Some("env-2"));
        }
    }

    #[test]
    fn another_apps_slash_command_is_not_ours() {
        let mut frame = slash("status");
        frame["payload"]["command"] = json!("/deploy");
        assert_eq!(decode_frame(&frame).unwrap().event, Event::Other);
    }

    #[test]
    fn an_acknowledgment_is_the_envelope_id_and_nothing_else() {
        assert_eq!(ack("env-1"), json!({"envelope_id": "env-1"}));
    }

    #[test]
    fn a_slash_answer_rides_on_the_acknowledgment_and_is_ephemeral() {
        let acked = ack_with_answer("env-2", "2 agent(s) installed, 1 active.");
        assert_eq!(acked["envelope_id"], "env-2");
        assert_eq!(acked["payload"]["response_type"], "ephemeral");
        assert_eq!(acked["payload"]["text"], "2 agent(s) installed, 1 active.");
    }

    #[test]
    fn neither_token_survives_a_scrub() {
        let leaked = "Slack refused chat.postMessage with Bearer \
                      test-1111-2222-abcdefghijklmnop and test-1-A0123-4567-secretvalue";
        let scrubbed = scrub_secrets(
            leaked,
            "test-1111-2222-abcdefghijklmnop",
            "test-1-A0123-4567-secretvalue",
        );
        assert!(!scrubbed.contains("abcdefghijklmnop"), "{scrubbed}");
        assert!(!scrubbed.contains("secretvalue"), "{scrubbed}");
        assert!(scrubbed.contains("<token>"), "{scrubbed}");
    }

    #[test]
    fn the_socket_ticket_never_survives_an_error_message() {
        let leaked = "IO error connecting to \
                      wss://wss.slack.com/link/?ticket=13c9c34e-1b8a-4f6f-9e2a-000000000000&\
                      app_id=A222: connection refused";
        let scrubbed = scrub_secrets(leaked, "xoxb-a", "xapp-b");
        assert!(!scrubbed.contains("13c9c34e"), "{scrubbed}");
        assert!(scrubbed.contains("ticket=<ticket>"), "{scrubbed}");
        assert!(scrubbed.contains("connection refused"), "{scrubbed}");
        assert!(scrubbed.contains("app_id=A222"), "{scrubbed}");
    }

    #[test]
    fn a_ticket_at_the_end_of_a_message_is_still_scrubbed() {
        let scrubbed = scrub_secrets("failed on wss://x/link/?ticket=SECRET", "", "");
        assert!(!scrubbed.contains("SECRET"), "{scrubbed}");
    }

    #[test]
    fn two_tickets_in_one_message_are_both_scrubbed() {
        let scrubbed = scrub_secrets("a ?ticket=ONE&x=1 then ?ticket=TWO", "", "");
        assert!(!scrubbed.contains("ONE"), "{scrubbed}");
        assert!(!scrubbed.contains("TWO"), "{scrubbed}");
        assert!(scrubbed.contains("x=1"), "{scrubbed}");
    }

    #[test]
    fn scrubbing_leaves_a_message_with_no_secret_alone() {
        let plain = "Slack refused chat.postMessage: channel_not_found";
        assert_eq!(scrub_secrets(plain, "xoxb-a", "xapp-b"), plain);
    }

    #[test]
    fn an_empty_token_is_not_substituted_into_every_gap() {
        assert_eq!(scrub_secrets("plain text", "", ""), "plain text");
    }

    #[test]
    fn a_long_reply_splits_at_slacks_limit_not_the_other_two() {
        let long = "x".repeat(9000);
        let parts = super::super::connector::split_response(
            super::super::connector::Platform::Slack,
            &long,
        );
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0].chars().count(), 4000);
        assert_eq!(parts.concat(), long);
    }

    #[test]
    fn the_api_takes_both_tokens_and_trims_its_base() {
        let api = Api::new(
            "https://slack.com/api/",
            "xoxb-bot",
            "xapp-app",
            std::time::Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(api.base, "https://slack.com/api");
        assert_eq!(api.bot_token, "xoxb-bot");
        assert_eq!(api.app_token, "xapp-app");
        assert_eq!(api.without_secrets("xoxb-bot xapp-app"), "<token> <token>");
    }

    #[test]
    fn a_chat_listing_says_what_it_could_not_look_at() {
        let at = crate::storage::scratch::root().join(format!(
            "resolute-slackfaults-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&at);
        let layout = crate::storage::Layout::at(at.clone());
        let dir = layout.agents().join("auditor");
        std::fs::create_dir_all(dir.join(crate::agents::identity::MANIFEST_FILE)).unwrap();

        let said = super::slash_answer(&layout, &super::SlashCommand::AgentList);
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
            "resolute-status-unread-slack-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&at);
        let layout = crate::storage::Layout::at(at.clone());
        let dir = layout.agents().join("minuteman");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(crate::agents::identity::MANIFEST_FILE), crate::agents::builtin::BUILTINS[0].manifest).unwrap();
        crate::agents::index::activate(&layout, "minuteman", crate::storage::perms::Policy::default()).unwrap();
        let control = super::slash_answer(&layout, &super::SlashCommand::Status);
        let index = crate::agents::index::path(&layout);
        std::fs::set_permissions(&index, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable_anyway = std::fs::read(&index).is_ok();
        let said = super::slash_answer(&layout, &super::SlashCommand::Status);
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
            let api = Api::new(&url, "fixture-bot", "fixture-app", within).unwrap();
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            let answer = runtime.block_on(async { api.call("auth.test", "fixture-bot", serde_json::json!({})).await });
            let sent = peer.join().unwrap();
            eprintln!("peer slack reply: large={large} bytes_sent={sent} elapsed={:?}", started.elapsed());
            if large { assert!(answer.as_ref().err().is_some_and(|why| why.contains("byte limit")), "oversized valid peer reply was accepted: {}", answer.is_ok()); }
            else { assert!(answer.is_ok(), "small reply control: {answer:?}"); }
        }
    }
}
