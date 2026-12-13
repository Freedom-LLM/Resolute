use serde_json::{Map, Value, json};

fn input_identity(object: &Map<String, Value>) -> Result<Option<String>, String> {
    match object.get("input_id") {
        None => Ok(None),
        Some(Value::String(id)) if !id.is_empty() && id.len() <= 128 && !id.chars().any(char::is_control) && !id.starts_with("daemon:") => Ok(Some(id.clone())),
        _ => Err("input_id must be a nonempty string of at most 128 bytes, without controls or the reserved daemon: prefix. The page must resend with a unique input identifier.".into()),
    }
}

pub const FRAMING: &str = "newline-delimited JSON, one object per line";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    pub mode: Option<String>,
    pub yes_fs_read: Vec<String>,
    pub skills: Vec<String>,
    pub agent: Option<String>,
    pub max_turns: Option<u32>,
    pub timeout_sec: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientMessage {
    AgentWake { project_path: String, agent: String, source: String, args: Value },
    SessionStart {
        project_path: String,
        model: String,
        detach: bool,
        task: Option<String>,
        asked: Asked,
        resume: Option<String>,
    },
    SessionAttach {
        session_id: String,
        view: View,
        cols: u16,
        rows: u16,
    },
    Input {
        input_id: Option<String>,
        session_id: String,
        text: String,
    },
    Answer {
        session_id: String,
        text: String,
        secret: bool,
        question: Option<u64>,
    },
    Keys {
        session_id: String,
        bytes: Vec<u8>,
        typed: bool,
    },
    Resize {
        session_id: String,
        cols: u16,
        rows: u16,
    },
    PermDecide {
        session_id: String,
        call_id: String,
        answer: Answer,
        typed: Option<String>,
        reason: Option<String>,
    },
    Detach {
        session_id: String,
    },
    TurnStop {
        session_id: String,
    },
    ControlTake {
        session_id: String,
    },
    End {
        session_id: String,
    },
    Kill {
        session_id: String,
        force: bool,
        reason: Option<String>,
    },
    GrantRevoke {
        session_id: String,
        grant_id: String,
    },
    McpReconnect {
        session_id: String,
        server: String,
    },
    Modes {
        session_id: String,
    },
    RebelOn { session_id: String, typed: String },
    ModeSet {
        session_id: String,
        mode: String,
        activate: bool,
    },
    ChronicleSteps {
        session_id: String,
        from_seq: Option<u64>,
        limit: Option<u64>,
        gaps: bool,
    },
    ChronicleEvent {
        session_id: String,
        seq: u64,
    },
    SessionEvents {
        session_id: String,
        from_seq: Option<u64>,
    },
    SessionGrants {
        session_id: String,
    },
    Plugins,
    Skills,
    Waiting,
    Canaries,
    CanaryAct {
        canary_id: String,
        action: String,
        through: Option<String>,
    },
    Projects,
    ProjectBoard {
        project_path: String,
        args: Map<String, Value>,
    },
    ProjectAdd {
        project_path: String,
        args: Map<String, Value>,
    },
    ProjectAssign {
        project_path: String,
        args: Map<String, Value>,
    },
    ProjectCheck {
        project_path: String,
        args: Map<String, Value>,
    },
    ProjectNote {
        project_path: String,
        args: Map<String, Value>,
    },
    ProjectReport {
        project_path: String,
        args: Map<String, Value>,
    },
    ProjectLog {
        project_path: String,
        args: Map<String, Value>,
    },
    ProjectAsk {
        project_path: String,
        text: String,
    },
    ProjectSettings {
        project_path: String,
    },
    ProjectSettingSet {
        project_path: String,
        key: String,
        value: String,
    },
    ProjectCreate {
        name: Option<String>,
        path: Option<String>,
        template: String,
    },
    ProjectCoordinator {
        project_path: String,
        session_id: String,
    },
    ProjectClose {
        project_path: String,
    },
    ProjectReopen {
        project_path: String,
    },
    ProjectRemove {
        project_path: String,
    },
    ProjectDeletePlan {
        project_path: String,
    },
    ProjectDelete {
        project_path: String,
        name: String,
        plan: String,
    },
    ProjectMove {
        project_path: String,
        to: String,
        password: String,
    },
    ProjectCopyNew {
        path: String,
        name: String,
    },
    ProjectAccept {
        project_id: String,
        project_path: String,
        identity: String,
        password: String,
    },
    CheckDirectory {
        path: String,
    },
    Providers,
    Models,
    ModelCatalog {
        provider: String,
    },
    ModelAdd(super::models::ModelToAdd),
    ModelSet {
        session_id: String,
        model: String,
    },
    Agents,
    AgentSharedMemory {
        agent: String,
        reads: bool,
    },
    ChatAnswering {
        on: bool,
    },
    AutomationTest {
        id: i64,
    },
    ForgetSession {
        session_id: String,
    },
    PinSession {
        session_id: String,
        pinned: bool,
    },
    RenameSession {
        session_id: String,
        label: String,
    },
    AttachFile {
        session_id: String,
        name: String,
        bytes: Vec<u8>,
    },
    Settings {
        keys: Vec<String>,
    },
    SettingSet {
        key: String,
        value: String,
    },
    SettingSetList {
        key: String,
        values: Vec<String>,
    },
    PlatformPair { platform: String, add_another: bool },
    PlatformPairStatus { platform: String },
    PlatformUnpair { platform: String, conversation: Option<String>, reset: bool },
    SecretSet {
        key: String,
        value: String,
    },
    DeployTargets,
    Deploy {
        session_id: String,
        platform: String,
        destination: String,
    },
    BackupStatus,
    BackupNow,
    BackupConfigure { enabled: bool, time: String, days: Vec<String>, keep: u64, folder: String, max_size: u64, password: String },
    UpdateStatus,
    UpdateInstall,
    ProviderReach {
        provider: String,
        base_url: String,
        api_key: String,
    },
    ProviderSave {
        provider: String,
        base_url: String,
        api_key: String,
        create: bool,
    },
    List {
        all: bool,
    },
    Latest {
        project_path: String,
    },
    Status {
        session_id: String,
    },
    Version,
    DaemonStatus,
    AgentSessions {
        agent: String,
    },
    Dashboard,
    Mcp {
        action: McpAction,
    },
    McpNetwork { action: String, value: String },
    StoreCall {
        store: String,
        action: String,
        args: Map<String, Value>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpAction {
    Start,
    Stop,
    Status,
    Clients,
    ReloadTokens,
}

impl McpAction {
    pub fn as_str(self) -> &'static str {
        match self {
            McpAction::Start => "start",
            McpAction::Stop => "stop",
            McpAction::Status => "status",
            McpAction::Clients => "clients",
            McpAction::ReloadTokens => "reload_tokens",
        }
    }

    pub fn parse(raw: &str) -> Option<McpAction> {
        Some(match raw {
            "start" => McpAction::Start,
            "stop" => McpAction::Stop,
            "status" => McpAction::Status,
            "clients" => McpAction::Clients,
            "reload_tokens" => McpAction::ReloadTokens,
            _ => return None,
        })
    }
}

pub const REFUSED_CONNECTION: &str = "refused_connection";

pub fn with_a_reason(mut frame: Value, reason: &str) -> Value {
    frame["reason"] = Value::from(reason);
    frame
}

pub fn the_reason_on(line: &str) -> Option<String> {
    serde_json::from_str::<Value>(line).ok()?.get("reason")?.as_str().map(str::to_string)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerMessage {
    Attached {
        session_id: String,
        role: Role,
        state: String,
    },
    Event {
        session_id: String,
        event: Value,
    },
    Output {
        session_id: String,
        bytes: Vec<u8>,
    },
    TerminalPreamble {
        session_id: String,
        bytes: Vec<u8>,
    },
    Closed {
        session_id: String,
        state: String,
        reason: String,
    },
    PermRequest {
        session_id: String,
        call_id: String,
        tool: String,
        summary: String,
        whole: String,
        classification: String,
        sandbox: String,
        grant_scope: String,
        folder_scope: String,
        facts: Vec<String>,
        details: Vec<String>,
        kind: String,
        heading: String,
        confirm: bool,
        needs_user_password: bool,
    },
    PermResolved {
        session_id: String,
        call_id: String,
        answer: Answer,
        settled_by: String,
    },
    Reminder {
        event_id: i64,
        title: String,
        location: String,
        fires_at: i64,
        starts_at: i64,
        snooze_lead: Option<i64>,
        made_by_session: Option<String>,
        written_by_session: Option<String>,
    },
    State {
        session_id: String,
        state: String,
    },
    Changed {
        session_id: String,
    },
    SessionsChanged,
    StoreChanged {
        store: String,
    },
    DaemonRestart {
        restart: Value,
    },
    SettingsChanged {
        keys: Vec<String>,
        revision: Option<String>,
    },
    ProjectChanged {
        project_path: String,
    },
    DeviceSeen {
        device: String,
        label: String,
        network: String,
    },
    BackupNotice { status: Value },
    UpdateAvailable {
        version: String,
        current: String,
    },
    Reply {
        data: Value,
    },
    Error {
        message: String,
    },
    Notice {
        message: String,
    },
    TextDelta {
        session_id: String,
        text: String,
        reset: bool,
    },
    SessionNotice {
        session_id: String,
        message: String,
    },
    Said {
        input_id: Option<String>,
        session_id: String,
        text: String,
        answer_is_secret: bool,
        kind: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Rendered,
    Events,
}

impl View {
    pub fn as_str(self) -> &'static str {
        match self {
            View::Rendered => "rendered",
            View::Events => "events",
        }
    }

    pub fn parse(raw: &str) -> Option<View> {
        match raw {
            "rendered" => Some(View::Rendered),
            "events" => Some(View::Events),
            _ => None,
        }
    }
}

pub fn to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

pub fn from_hex(text: &str) -> Result<Vec<u8>, String> {
    if !text.len().is_multiple_of(2) {
        return Err("hex payload has an odd length".to_string());
    }
    if let Some(stray) = text.chars().find(|c| !c.is_ascii_hexdigit()) {
        return Err(format!("`{}` is not a hex byte", stray.escape_default()));
    }
    (0..text.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&text[i..i + 2], 16)
                .map_err(|_| format!("`{}` is not a hex byte", &text[i..i + 2]))
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Interactive,
    ReadOnly,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Interactive => "interactive",
            Role::ReadOnly => "read_only",
        }
    }

    pub fn parse(raw: &str) -> Option<Role> {
        match raw {
            "interactive" => Some(Role::Interactive),
            "read_only" => Some(Role::ReadOnly),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Once,
    Deny,
    Session,
    Folder,
    Always,
}

impl Answer {
    pub fn as_str(self) -> &'static str {
        match self {
            Answer::Once => "once",
            Answer::Deny => "deny",
            Answer::Session => "session",
            Answer::Folder => "folder",
            Answer::Always => "always",
        }
    }

    pub fn parse(raw: &str) -> Option<Answer> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "once" | "y" | "yes" => Some(Answer::Once),
            "deny" | "n" | "no" => Some(Answer::Deny),
            "session" | "s" => Some(Answer::Session),
            "always" | "p" => Some(Answer::Always),
            "folder" | "f" => Some(Answer::Folder),
            _ => None,
        }
    }
}

fn field<'a>(object: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    object.get(name).and_then(Value::as_str)
}

fn a_flag(object: &Map<String, Value>, name: &str) -> Result<bool, String> {
    match object.get(name) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(held)) => Ok(*held),
        Some(other) => Err(format!("`{name}` is true or false, and this one is {}. Nothing was done.", kind_of_value(other))),
    }
}

fn a_value_written_as_text(object: &Map<String, Value>) -> Result<String, String> {
    match object.get("value") {
        Some(Value::String(value)) => Ok(value.clone()),
        Some(other) => Err(format!(
            "`value` is sent as text, and this one is {}; send it as a string, or \"\" to clear the setting. Nothing was changed.",
            kind_of_value(other)
        )),
        None => Err("`value` is required; send \"\" to clear the setting. Nothing was changed.".to_string()),
    }
}

fn required(object: &Map<String, Value>, name: &str) -> Result<String, String> {
    match object.get(name) {
        Some(Value::String(held)) => Ok(held.clone()),
        Some(other) => Err(format!("`{name}` is sent as text, and this one is {}", kind_of_value(other))),
        None => Err(format!("`{name}` is required")),
    }
}

pub(crate) fn kind_of_value(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

fn text_or_whole(object: &Map<String, Value>, name: &str) -> Result<String, String> {
    match object.get(name) {
        Some(Value::Number(held)) if held.is_u64() => Ok(held.to_string()),
        _ => required(object, name),
    }
}

fn number_field(object: &Map<String, Value>, name: &str) -> Result<i64, String> {
    object
        .get(name)
        .and_then(Value::as_i64)
        .ok_or_else(|| format!("`{name}` is required and is a whole number of seconds"))
}

fn optional_whole(object: &Map<String, Value>, name: &str, most: u64) -> Result<Option<u64>, String> {
    match object.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(held) => held
            .as_u64()
            .filter(|n| *n <= most)
            .map(Some)
            .ok_or_else(|| format!("`{name}` is {}, and it must be a whole number from 0 to {most}. Nothing was started.", kind_of_value(held))),
    }
}

fn a_window(object: &Map<String, Value>) -> Result<Option<u64>, String> {
    match object.get("window") {
        None | Some(Value::Null) => Ok(None),
        Some(held) => held
            .as_u64()
            .filter(|tokens| *tokens <= u64::from(u32::MAX))
            .map(Some)
            .ok_or_else(|| format!("`window` is {}, and it must be a whole number of tokens from 1 to {}. Nothing was added.", kind_of_value(held), u32::MAX)),
    }
}

fn optional_flag(object: &Map<String, Value>, name: &str, fallback: bool) -> Result<bool, String> {
    match object.get(name) {
        None | Some(Value::Null) => Ok(fallback),
        Some(held) => held
            .as_bool()
            .ok_or_else(|| format!("`{name}` is {}, and it must be true or false. Nothing was changed.", kind_of_value(held))),
    }
}

fn these_fields(object: &Map<String, Value>, read: &[&str]) -> Map<String, Value> {
    object
        .iter()
        .filter(|(name, _)| read.contains(&name.as_str()))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

fn dimension(object: &Map<String, Value>, name: &str, fallback: u16) -> u16 {
    object
        .get(name)
        .and_then(Value::as_u64)
        .filter(|n| *n > 0)
        .map(|n| n.min(1000) as u16)
        .unwrap_or(fallback)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach<'a> {
    NamesNoSession,
    APageMustBeWatching(&'a str),
    ARowActionOnAnyListedSession(&'a str),
}

impl ClientMessage {
    pub fn project_action(&self) -> Option<(&'static str, &str, &Map<String, Value>)> {
        Some(match self {
            ClientMessage::ProjectBoard { project_path, args } => ("board", project_path, args),
            ClientMessage::ProjectAdd { project_path, args } => ("add", project_path, args),
            ClientMessage::ProjectAssign { project_path, args } => ("assign", project_path, args),
            ClientMessage::ProjectCheck { project_path, args } => ("check", project_path, args),
            ClientMessage::ProjectNote { project_path, args } => ("note", project_path, args),
            ClientMessage::ProjectReport { project_path, args } => ("report", project_path, args),
            ClientMessage::ProjectLog { project_path, args } => ("log", project_path, args),
            _ => return None,
        })
    }

    pub fn reaches(&self) -> Reach<'_> {
        match self {
            ClientMessage::PermDecide { session_id, .. }
            | ClientMessage::Input { session_id, .. }
            | ClientMessage::Answer { session_id, .. }
            | ClientMessage::Keys { session_id, .. }
            | ClientMessage::Resize { session_id, .. }
            | ClientMessage::Detach { session_id }
            | ClientMessage::TurnStop { session_id }
            | ClientMessage::ControlTake { session_id }
            | ClientMessage::GrantRevoke { session_id, .. }
            | ClientMessage::McpReconnect { session_id, .. }
            | ClientMessage::Modes { session_id }
            | ClientMessage::RebelOn { session_id, .. }
            | ClientMessage::ModeSet { session_id, .. }
            | ClientMessage::ModelSet { session_id, .. }
            | ClientMessage::ChronicleSteps { session_id, .. }
            | ClientMessage::ChronicleEvent { session_id, .. }
            | ClientMessage::SessionEvents { session_id, .. }
            | ClientMessage::SessionGrants { session_id }
            | ClientMessage::AttachFile { session_id, .. }
            | ClientMessage::Deploy { session_id, .. }
            | ClientMessage::Status { session_id } => Reach::APageMustBeWatching(session_id),
            ClientMessage::End { session_id }
            | ClientMessage::Kill { session_id, .. }
            | ClientMessage::ForgetSession { session_id }
            | ClientMessage::PinSession { session_id, .. }
            | ClientMessage::RenameSession { session_id, .. }
            | ClientMessage::ProjectCoordinator { session_id, .. } => {
                Reach::ARowActionOnAnyListedSession(session_id)
            }
            ClientMessage::SessionStart { .. }
            | ClientMessage::SessionAttach { .. }
            | ClientMessage::Plugins
            | ClientMessage::Skills
            | ClientMessage::Waiting
            | ClientMessage::Canaries
            | ClientMessage::CanaryAct { .. }
            | ClientMessage::Projects
            | ClientMessage::ProjectBoard { .. }
            | ClientMessage::ProjectAdd { .. }
            | ClientMessage::ProjectAssign { .. }
            | ClientMessage::ProjectCheck { .. }
            | ClientMessage::ProjectNote { .. }
            | ClientMessage::ProjectReport { .. }
            | ClientMessage::ProjectLog { .. }
            | ClientMessage::ProjectCreate { .. }
            | ClientMessage::ProjectClose { .. }
            | ClientMessage::ProjectReopen { .. }
            | ClientMessage::ProjectRemove { .. }
            | ClientMessage::ProjectDeletePlan { .. }
            | ClientMessage::ProjectDelete { .. }
            | ClientMessage::ProjectMove { .. }
            | ClientMessage::ProjectCopyNew { .. }
            | ClientMessage::ProjectAccept { .. }
            | ClientMessage::ProjectAsk { .. }
            | ClientMessage::ProjectSettings { .. }
            | ClientMessage::ProjectSettingSet { .. }
            | ClientMessage::CheckDirectory { .. }
            | ClientMessage::Providers
            | ClientMessage::Models
            | ClientMessage::ModelCatalog { .. }
            | ClientMessage::ModelAdd(_)
            | ClientMessage::Agents
            | ClientMessage::AgentSharedMemory { .. }
            | ClientMessage::ChatAnswering { .. }
            | ClientMessage::AutomationTest { .. }
            | ClientMessage::Settings { .. }
            | ClientMessage::SettingSet { .. }
            | ClientMessage::SettingSetList { .. }
            | ClientMessage::PlatformPair { .. }
            | ClientMessage::PlatformPairStatus { .. }
            | ClientMessage::PlatformUnpair { .. }
            | ClientMessage::SecretSet { .. }
            | ClientMessage::DeployTargets
            | ClientMessage::BackupStatus
            | ClientMessage::BackupNow
            | ClientMessage::BackupConfigure { .. }
            | ClientMessage::UpdateStatus
            | ClientMessage::UpdateInstall
            | ClientMessage::ProviderReach { .. }
            | ClientMessage::ProviderSave { .. }
            | ClientMessage::List { .. }
            | ClientMessage::Latest { .. }
            | ClientMessage::Version
            | ClientMessage::DaemonStatus
            | ClientMessage::AgentSessions { .. }
            | ClientMessage::Dashboard
            | ClientMessage::Mcp { .. }
            | ClientMessage::McpNetwork { .. }
            | ClientMessage::AgentWake { .. }
            | ClientMessage::StoreCall { .. } => Reach::NamesNoSession,
        }
    }
}

impl ClientMessage {
    pub fn to_json(&self) -> Value {
        match self {
            ClientMessage::AgentWake { project_path, agent, source, args } => json!({"type":"agent.wake", "project_path":project_path, "agent":agent, "source":source, "args":args}),
            ClientMessage::SessionStart {
                project_path,
                model,
                detach,
                task,
                asked,
                resume,
            } => {
                let mut message = json!({
                    "type": "session.start",
                    "project_path": project_path,
                    "model": model,
                    "detach": detach,
                });
                if let Some(task) = task {
                    message["task"] = Value::from(task.clone());
                }
                if let Some(resume) = resume {
                    message["resume"] = Value::from(resume.clone());
                }
                if let Some(mode) = &asked.mode {
                    message["mode"] = Value::from(mode.clone());
                }
                if !asked.yes_fs_read.is_empty() {
                    message["yes_fs_read"] = Value::from(asked.yes_fs_read.clone());
                }
                if !asked.skills.is_empty() {
                    message["skills"] = Value::from(asked.skills.clone());
                }
                if let Some(agent) = &asked.agent {
                    message["agent"] = Value::from(agent.clone());
                }
                if let Some(turns) = asked.max_turns {
                    message["max_turns"] = Value::from(turns);
                }
                if let Some(seconds) = asked.timeout_sec {
                    message["timeout_sec"] = Value::from(seconds);
                }
                message
            }
            ClientMessage::SessionAttach {
                session_id,
                view,
                cols,
                rows,
            } => json!({
                "type": "session.attach",
                "session_id": session_id,
                "view": view.as_str(),
                "cols": cols,
                "rows": rows,
            }),
            ClientMessage::Input { session_id, text, input_id } => {
                let mut value = json!({"type": "input", "session_id": session_id, "text": text});
                if let Some(input_id) = input_id { value["input_id"] = json!(input_id); }
                value
            }
            ClientMessage::Answer { session_id, text, secret, question } => {
                let mut sent = json!({"type": "answer", "session_id": session_id, "text": text, "secret": secret});
                if let Some(question) = question {
                    sent["question"] = json!(question);
                }
                sent
            }
            ClientMessage::Keys { session_id, bytes, typed } => json!({
                "type": "keys",
                "session_id": session_id,
                "bytes": to_hex(bytes),
                "typed": typed,
            }),
            ClientMessage::Resize {
                session_id,
                cols,
                rows,
            } => json!({
                "type": "resize",
                "session_id": session_id,
                "cols": cols,
                "rows": rows,
            }),
            ClientMessage::PermDecide {
                session_id,
                call_id,
                answer,
                typed,
                reason,
            } => json!({
                "type": "perm.decide",
                "session_id": session_id,
                "call_id": call_id,
                "answer": answer.as_str(),
                "typed": typed,
                "reason": reason,
            }),
            ClientMessage::Detach { session_id } => {
                json!({"type": "detach", "session_id": session_id})
            }
            ClientMessage::TurnStop { session_id } => {
                json!({"type": "turn.stop", "session_id": session_id})
            }
            ClientMessage::ControlTake { session_id } => {
                json!({"type": "control.take", "session_id": session_id})
            }
            ClientMessage::End { session_id } => {
                json!({"type": "end", "session_id": session_id})
            }
            ClientMessage::Kill {
                session_id,
                force,
                reason,
            } => match reason {
                Some(reason) => json!({
                    "type": "kill",
                    "session_id": session_id,
                    "force": force,
                    "reason": reason,
                }),
                None => json!({"type": "kill", "session_id": session_id, "force": force}),
            },
            ClientMessage::GrantRevoke {
                session_id,
                grant_id,
            } => json!({
                "type": "grant.revoke",
                "session_id": session_id,
                "grant_id": grant_id,
            }),
            ClientMessage::List { all } => json!({"type": "list", "all": all}),
            ClientMessage::Latest { project_path } => {
                json!({"type": "latest", "project_path": project_path})
            }
            ClientMessage::Status { session_id } => {
                json!({"type": "status", "session_id": session_id})
            }
            ClientMessage::Version => json!({"type": "version"}),
            ClientMessage::DaemonStatus => json!({"type": "daemon.status"}),
            ClientMessage::AgentSessions { agent } => {
                json!({"type": "agent_sessions", "agent": agent})
            }
            ClientMessage::Dashboard => json!({"type": "dashboard"}),
            ClientMessage::Modes { session_id } => {
                json!({"type": "modes", "session_id": session_id})
            }
            ClientMessage::RebelOn { session_id, typed } => json!({"type": "rebel.on", "session_id": session_id, "typed": typed}),
            ClientMessage::ModeSet {
                session_id,
                mode,
                activate,
            } => json!({
                "type": "mode.set",
                "session_id": session_id,
                "mode": mode,
                "activate": activate,
            }),
            ClientMessage::SessionGrants { session_id } => {
                json!({"type": "session.grants", "session_id": session_id})
            }
            ClientMessage::SessionEvents {
                session_id,
                from_seq,
            } => json!({
                "type": "session.events",
                "session_id": session_id,
                "from_seq": from_seq,
            }),
            ClientMessage::ChronicleSteps { session_id, from_seq, limit, gaps } => json!({
                "type": "chronicle.steps",
                "session_id": session_id,
                "from_seq": from_seq,
                "limit": limit,
                "gaps": gaps,
            }),
            ClientMessage::ChronicleEvent { session_id, seq } => json!({"type": "chronicle.event", "session_id": session_id, "seq": seq}),
            ClientMessage::Plugins => json!({"type": "plugins"}),
            ClientMessage::Skills => json!({"type": "skills"}),
            ClientMessage::Waiting => json!({"type": "waiting"}),
            ClientMessage::Canaries => json!({"type": "canaries"}),
            ClientMessage::CanaryAct { canary_id, action, through } => json!({"type": "canary.act", "canary_id": canary_id, "action": action, "through": through}),
            ClientMessage::Projects => json!({"type": "projects"}),
            ClientMessage::ProjectBoard { project_path, args } => {
                let mut out = json!({"type": "project.board", "project_path": project_path});
                for (name, value) in args {
                    out[name.as_str()] = value.clone();
                }
                out
            }
            ClientMessage::ProjectAdd { project_path, args } => {
                let mut out = json!({"type": "project.add", "project_path": project_path});
                for (name, value) in args {
                    out[name.as_str()] = value.clone();
                }
                out
            }
            ClientMessage::ProjectAssign { project_path, args } => {
                let mut out = json!({"type": "project.assign", "project_path": project_path});
                for (name, value) in args {
                    out[name.as_str()] = value.clone();
                }
                out
            }
            ClientMessage::ProjectCheck { project_path, args } => {
                let mut out = json!({"type": "project.check", "project_path": project_path});
                for (name, value) in args {
                    out[name.as_str()] = value.clone();
                }
                out
            }
            ClientMessage::ProjectNote { project_path, args } => {
                let mut out = json!({"type": "project.note", "project_path": project_path});
                for (name, value) in args {
                    out[name.as_str()] = value.clone();
                }
                out
            }
            ClientMessage::ProjectReport { project_path, args } => {
                let mut out = json!({"type": "project.report", "project_path": project_path});
                for (name, value) in args {
                    out[name.as_str()] = value.clone();
                }
                out
            }
            ClientMessage::ProjectLog { project_path, args } => {
                let mut out = json!({"type": "project.log", "project_path": project_path});
                for (name, value) in args {
                    out[name.as_str()] = value.clone();
                }
                out
            }
            ClientMessage::ProjectSettings { project_path } => json!({
                "type": "project.settings",
                "project_path": project_path,
            }),
            ClientMessage::ProjectSettingSet { project_path, key, value } => json!({
                "type": "project.setting.set",
                "project_path": project_path,
                "key": key,
                "value": value,
            }),
            ClientMessage::ProjectAsk { project_path, text } => json!({
                "type": "project.ask",
                "project_path": project_path,
                "text": text,
            }),
            ClientMessage::ProjectCreate { name, path, template } => json!({
                "type": "project.create",
                "name": name,
                "path": path,
                "template": template,
            }),
            ClientMessage::ProjectCoordinator { project_path, session_id } => json!({
                "type": "project.coordinator",
                "project_path": project_path,
                "session_id": session_id,
            }),
            ClientMessage::ProjectClose { project_path } => json!({
                "type": "project.close",
                "project_path": project_path,
            }),
            ClientMessage::ProjectReopen { project_path } => json!({
                "type": "project.reopen",
                "project_path": project_path,
            }),
            ClientMessage::ProjectRemove { project_path } => json!({
                "type": "project.remove",
                "project_path": project_path,
            }),
            ClientMessage::ProjectDeletePlan { project_path } => json!({
                "type": "project.delete.plan",
                "project_path": project_path,
            }),
            ClientMessage::ProjectMove { project_path, to, password } => json!({"type": "project.move", "project_path": project_path, "to": to, "password": password}),
            ClientMessage::ProjectCopyNew { path, name } => json!({"type": "project.copy.new", "path": path, "name": name}),
            ClientMessage::ProjectAccept { project_id, project_path, identity, password } => {
                json!({"type": "project.accept", "project_id": project_id, "project_path": project_path, "identity": identity, "password": password})
            }
            ClientMessage::ProjectDelete { project_path, name, plan } => json!({
                "type": "project.delete",
                "project_path": project_path,
                "name": name,
                "plan": plan,
            }),
            ClientMessage::CheckDirectory { path } => {
                json!({"type": "directory.check", "path": path})
            }
            ClientMessage::Providers => json!({"type": "providers"}),
            ClientMessage::Models => json!({"type": "models"}),
            ClientMessage::ModelCatalog { provider } => json!({"type": "model.catalog", "provider": provider}),
            ClientMessage::ModelAdd(asked) => {
                json!({"type": "model.add", "id": asked.id, "provider": asked.provider, "name": asked.name, "window": asked.window})
            }
            ClientMessage::ModelSet { session_id, model } => {
                json!({"type": "model.set", "session_id": session_id, "model": model})
            }
            ClientMessage::Agents => json!({"type": "agents"}),
            ClientMessage::AgentSharedMemory { agent, reads } => {
                json!({"type": "agent.shared_memory", "agent": agent, "reads": reads})
            }
            ClientMessage::ChatAnswering { on } => json!({"type": "chat.answering", "on": on}),
            ClientMessage::AutomationTest { id } => {
                json!({"type": "automation.test", "id": id})
            }
            ClientMessage::ForgetSession { session_id } => {
                json!({"type": "session.forget", "session_id": session_id})
            }
            ClientMessage::PinSession { session_id, pinned } => {
                json!({"type": "session.pin", "session_id": session_id, "pinned": pinned})
            }
            ClientMessage::RenameSession { session_id, label } => {
                json!({"type": "session.rename", "session_id": session_id, "label": label})
            }
            ClientMessage::AttachFile {
                session_id,
                name,
                bytes,
            } => json!({
                "type": "session.attach_file",
                "session_id": session_id,
                "name": name,
                "bytes": to_hex(bytes),
            }),
            ClientMessage::Settings { keys } => json!({"type": "settings", "keys": keys}),
            ClientMessage::SettingSetList { key, values } => json!({"type": "setting.set_list", "key": key, "values": values}),
            ClientMessage::SettingSet { key, value } => {
                json!({"type": "setting.set", "key": key, "value": value})
            }
            ClientMessage::PlatformPair { platform, add_another } => json!({"type": "platform.pair", "platform": platform, "add_another": add_another}),
            ClientMessage::PlatformPairStatus { platform } => json!({"type": "platform.pair.status", "platform": platform}),
            ClientMessage::PlatformUnpair { platform, conversation, reset } => json!({"type": "platform.unpair", "platform": platform, "conversation": conversation, "reset": reset}),
            ClientMessage::SecretSet { key, value } => {
                json!({"type": "secret.set", "key": key, "value": value})
            }
            ClientMessage::DeployTargets => json!({"type": "deploy.targets"}),
            ClientMessage::Deploy {
                session_id,
                platform,
                destination,
            } => json!({
                "type": "deploy",
                "session_id": session_id,
                "platform": platform,
                "destination": destination,
            }),
            ClientMessage::BackupStatus => json!({"type": "backup.status"}),
            ClientMessage::BackupNow => json!({"type": "backup.now"}),
            ClientMessage::BackupConfigure { enabled, time, days, keep, folder, max_size, password } => json!({"type": "backup.configure", "enabled": enabled, "time": time, "days": days, "keep": keep, "folder": folder, "max_size": max_size, "password": password}),
            ClientMessage::UpdateStatus => json!({"type": "update.status"}),
            ClientMessage::UpdateInstall => json!({"type": "update.install"}),
            ClientMessage::ProviderReach {
                provider,
                base_url,
                api_key,
            } => json!({
                "type": "provider.reach",
                "provider": provider,
                "base_url": base_url,
                "api_key": api_key,
            }),
            ClientMessage::ProviderSave {
                provider,
                base_url,
                api_key,
                create,
            } => json!({
                "type": "provider.save",
                "provider": provider,
                "base_url": base_url,
                "api_key": api_key,
                "create": create,
            }),
            ClientMessage::StoreCall {
                store,
                action,
                args,
            } => json!({
                "type": "store",
                "store": store,
                "action": action,
                "args": Value::Object(args.clone()),
            }),
            ClientMessage::McpNetwork { action, value } => json!({"type": "mcp.network", "action": action, "value": value}),
            ClientMessage::Mcp { action } => {
                json!({"type": "mcp", "action": action.as_str()})
            }
            ClientMessage::McpReconnect { session_id, server } => {
                json!({"type": "mcp_reconnect", "session_id": session_id, "server": server})
            }
        }
    }

    pub fn parse(line: &str) -> Result<ClientMessage, String> {
        let value: Value =
            serde_json::from_str(line.trim()).map_err(|e| format!("not JSON: {e}"))?;
        let object = value.as_object().ok_or("a message must be a JSON object")?;
        let kind = required(object, "type")?;
        Ok(match kind.as_str() {
            "agent.wake" => ClientMessage::AgentWake { project_path: required(object, "project_path")?, agent: required(object, "agent")?, source: required(object, "source")?, args: object.get("args").cloned().unwrap_or(Value::Null) },
            "session.start" => ClientMessage::SessionStart {
                project_path: required(object, "project_path")?,
                model: required(object, "model")?,
                detach: a_flag(object, "detach")?,
                task: object
                    .get("task")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                resume: object
                    .get("resume")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                asked: Asked {
                    mode: object
                        .get("mode")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    yes_fs_read: object
                        .get("yes_fs_read")
                        .and_then(Value::as_array)
                        .map(|patterns| {
                            patterns
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default(),
                    skills: object
                        .get("skills")
                        .and_then(Value::as_array)
                        .map(|names| {
                            names
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default(),
                    agent: object
                        .get("agent")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    max_turns: optional_whole(object, "max_turns", u32::MAX as u64)?
                        .map(|turns| turns as u32),
                    timeout_sec: optional_whole(object, "timeout_sec", u32::MAX as u64)?,
                },
            },
            "session.attach" => ClientMessage::SessionAttach {
                session_id: required(object, "session_id")?,
                view: match field(object, "view") {
                    Some(raw) => {
                        View::parse(raw).ok_or_else(|| format!("`{raw}` is not a view"))?
                    }
                    None => View::Rendered,
                },
                cols: dimension(object, "cols", 80),
                rows: dimension(object, "rows", 24),
            },
            "input" => ClientMessage::Input {
                input_id: input_identity(object)?, session_id: required(object, "session_id")?,
                text: required(object, "text")?,
            },
            "answer" => ClientMessage::Answer {
                session_id: required(object, "session_id")?,
                text: required(object, "text")?,
                secret: a_flag(object, "secret")?,
                question: match object.get("question") {
                    None | Some(Value::Null) => None,
                    Some(held) => Some(held.as_u64().ok_or_else(|| {
                        format!("`question` is {}, and it must be the whole number the session's status gave the question. The answer was not sent.", kind_of_value(held))
                    })?),
                },
            },
            "keys" => ClientMessage::Keys {
                session_id: required(object, "session_id")?,
                bytes: from_hex(&required(object, "bytes")?)?,
                typed: object.get("typed").and_then(Value::as_bool).unwrap_or(false),
            },
            "resize" => ClientMessage::Resize {
                session_id: required(object, "session_id")?,
                cols: dimension(object, "cols", 80),
                rows: dimension(object, "rows", 24),
            },
            "perm.decide" => {
                let raw = required(object, "answer")?;
                ClientMessage::PermDecide {
                    session_id: required(object, "session_id")?,
                    call_id: required(object, "call_id")?,
                    answer: Answer::parse(&raw).ok_or_else(|| {
                        format!(
                            "`{raw}` is not a decision. The operator must choose y (this call), n (deny), s (this session), p (always, only for a named folder), or f (the offered folder for this session)."
                        )
                    })?,
                    typed: field(object, "typed").map(str::to_string),
                    reason: field(object, "reason").map(str::to_string),
                }
            }
            "detach" => ClientMessage::Detach {
                session_id: required(object, "session_id")?,
            },
            "turn.stop" => ClientMessage::TurnStop {
                session_id: required(object, "session_id")?,
            },
            "control.take" => ClientMessage::ControlTake {
                session_id: required(object, "session_id")?,
            },
            "end" => ClientMessage::End {
                session_id: required(object, "session_id")?,
            },
            "kill" => ClientMessage::Kill {
                session_id: required(object, "session_id")?,
                force: a_flag(object, "force")?,
                reason: object
                    .get("reason")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string),
            },
            "grant.revoke" => ClientMessage::GrantRevoke {
                session_id: required(object, "session_id")?,
                grant_id: text_or_whole(object, "grant_id")?,
            },
            "mcp_reconnect" => ClientMessage::McpReconnect {
                session_id: required(object, "session_id")?,
                server: required(object, "server")?,
            },
            "list" => ClientMessage::List {
                all: a_flag(object, "all")?,
            },
            "latest" => ClientMessage::Latest {
                project_path: required(object, "project_path")?,
            },
            "status" => ClientMessage::Status {
                session_id: required(object, "session_id")?,
            },
            "version" => ClientMessage::Version,
            "daemon.status" => ClientMessage::DaemonStatus,
            "agent_sessions" => ClientMessage::AgentSessions {
                agent: required(object, "agent")?,
            },
            "dashboard" => ClientMessage::Dashboard,
            "modes" => ClientMessage::Modes {
                session_id: field(object, "session_id").unwrap_or_default().to_string(),
            },
            "plugins" => ClientMessage::Plugins,
            "skills" => ClientMessage::Skills,
            "waiting" => ClientMessage::Waiting,
            "canaries" => ClientMessage::Canaries,
            "canary.act" => ClientMessage::CanaryAct {
                canary_id: required(object, "canary_id")?,
                action: required(object, "action")?,
                through: field(object, "through").map(str::to_string),
            },
            "projects" => ClientMessage::Projects,
            "project.board" => ClientMessage::ProjectBoard {
                project_path: required(object, "project_path")?,
                args: these_fields(object, &[]),
            },
            "project.add" => ClientMessage::ProjectAdd {
                project_path: required(object, "project_path")?,
                args: these_fields(object, &["title", "parent", "detail", "checks", "blocks"]),
            },
            "project.assign" => ClientMessage::ProjectAssign {
                project_path: required(object, "project_path")?,
                args: these_fields(object, &["card", "owner", "session_id"]),
            },
            "project.check" => ClientMessage::ProjectCheck {
                project_path: required(object, "project_path")?,
                args: these_fields(object, &["card", "index", "passed", "proof"]),
            },
            "project.note" => ClientMessage::ProjectNote {
                project_path: required(object, "project_path")?,
                args: these_fields(object, &["card", "text", "kind", "options", "to", "answers"]),
            },
            "project.report" => ClientMessage::ProjectReport {
                project_path: required(object, "project_path")?,
                args: these_fields(object, &["card", "shift"]),
            },
            "project.log" => ClientMessage::ProjectLog {
                project_path: required(object, "project_path")?,
                args: these_fields(object, &["before", "limit"]),
            },
            "project.settings" => ClientMessage::ProjectSettings {
                project_path: required(object, "project_path")?,
            },
            "project.setting.set" => ClientMessage::ProjectSettingSet {
                project_path: required(object, "project_path")?,
                key: required(object, "key")?,
                value: a_value_written_as_text(object)?,
            },
            "project.ask" => ClientMessage::ProjectAsk {
                project_path: required(object, "project_path")?,
                text: required(object, "text")?,
            },
            "project.create" => ClientMessage::ProjectCreate {
                name: field(object, "name").map(str::to_string),
                path: field(object, "path").map(str::to_string),
                template: field(object, "template").unwrap_or("none").to_string(),
            },
            "project.coordinator" => ClientMessage::ProjectCoordinator {
                project_path: required(object, "project_path")?,
                session_id: required(object, "session_id")?,
            },
            "project.close" => ClientMessage::ProjectClose {
                project_path: required(object, "project_path")?,
            },
            "project.reopen" => ClientMessage::ProjectReopen {
                project_path: required(object, "project_path")?,
            },
            "project.remove" => ClientMessage::ProjectRemove {
                project_path: required(object, "project_path")?,
            },
            "project.delete.plan" => ClientMessage::ProjectDeletePlan {
                project_path: required(object, "project_path")?,
            },
            "project.move" => ClientMessage::ProjectMove {
                project_path: required(object, "project_path")?,
                to: required(object, "to")?,
                password: required(object, "password")?,
            },
            "project.copy.new" => ClientMessage::ProjectCopyNew {
                path: required(object, "path")?,
                name: required(object, "name")?,
            },
            "project.accept" => ClientMessage::ProjectAccept {
                project_id: required(object, "project_id")?,
                project_path: required(object, "project_path")?,
                identity: required(object, "identity")?,
                password: required(object, "password")?,
            },
            "project.delete" => ClientMessage::ProjectDelete {
                project_path: required(object, "project_path")?,
                name: required(object, "name")?,
                plan: required(object, "plan")?,
            },
            "directory.check" => ClientMessage::CheckDirectory {
                path: required(object, "path")?,
            },
            "providers" => ClientMessage::Providers,
            "models" => ClientMessage::Models,
            "model.catalog" => ClientMessage::ModelCatalog {
                provider: field(object, "provider").filter(|named| !named.is_empty()).unwrap_or(super::models::A_PAGES_PROVIDER).to_string(),
            },
            "model.add" => {
                if let Some(other) = object.keys().find(|name| !super::models::A_MODEL_ADD_READS.contains(&name.as_str())) {
                    return Err(format!(
                        "A model.add message takes `id`, `provider`, `name` and `window`, and `{other}` is not one of them. Nothing was added."
                    ));
                }
                ClientMessage::ModelAdd(super::models::ModelToAdd {
                    id: required(object, "id")?,
                    provider: field(object, "provider").filter(|named| !named.is_empty()).unwrap_or(super::models::A_PAGES_PROVIDER).to_string(),
                    name: field(object, "name").map(str::to_string),
                    window: a_window(object)?,
                })
            }
            "model.set" => ClientMessage::ModelSet {
                session_id: required(object, "session_id")?,
                model: required(object, "model")?,
            },
            "agents" => ClientMessage::Agents,
            "agent.shared_memory" => ClientMessage::AgentSharedMemory {
                agent: required(object, "agent")?,
                reads: a_flag(object, "reads")?,
            },
            "chat.answering" => ClientMessage::ChatAnswering { on: a_flag(object, "on")? },
            "session.forget" => ClientMessage::ForgetSession {
                session_id: required(object, "session_id")?,
            },
            "session.pin" => ClientMessage::PinSession {
                session_id: required(object, "session_id")?,
                pinned: a_flag(object, "pinned")?,
            },
            "session.rename" => ClientMessage::RenameSession {
                session_id: required(object, "session_id")?,
                label: field(object, "label").unwrap_or_default().to_string(),
            },
            "session.attach_file" => ClientMessage::AttachFile {
                session_id: field(object, "session_id").unwrap_or_default().to_string(),
                name: required(object, "name")?,
                bytes: from_hex(&required(object, "bytes")?)?,
            },
            "settings" => ClientMessage::Settings {
                keys: object
                    .get("keys")
                    .and_then(Value::as_array)
                    .map(|held| {
                        held.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default(),
            },
            "setting.set" => ClientMessage::SettingSet {
                key: required(object, "key")?,
                value: a_value_written_as_text(object)?,
            },
            "setting.set_list" => ClientMessage::SettingSetList {
                key: required(object, "key")?,
                values: object.get("values").and_then(Value::as_array)
                    .ok_or_else(|| "The operator must supply a list save with `values`, an array of strings (an empty array clears the list). Nothing was saved.".to_string())?
                    .iter().map(|value| value.as_str().map(str::to_string)
                        .ok_or_else(|| format!("List value `{value}` must be a string. Supply each value as text; nothing was saved.")))
                    .collect::<Result<Vec<_>, _>>()?,
            },
            "platform.pair" => ClientMessage::PlatformPair { platform: required(object, "platform")?, add_another: optional_flag(object, "add_another", false)? },
            "platform.pair.status" => ClientMessage::PlatformPairStatus { platform: required(object, "platform")? },
            "platform.unpair" => ClientMessage::PlatformUnpair { platform: required(object, "platform")?, conversation: match object.get("conversation") { None | Some(Value::Null) => None, _ => Some(required(object, "conversation")?) }, reset: match object.get("reset") { None | Some(Value::Null) => false, Some(Value::Bool(reset)) => *reset, Some(_) => return Err("`reset` must be true or false".into()) } },
            "secret.set" => ClientMessage::SecretSet {
                key: required(object, "key")?,
                value: a_value_written_as_text(object)?,
            },
            "deploy.targets" => ClientMessage::DeployTargets,
            "deploy" => ClientMessage::Deploy {
                session_id: required(object, "session_id")?,
                platform: required(object, "platform")?,
                destination: field(object, "destination").unwrap_or_default().to_string(),
            },
            "automation.test" => ClientMessage::AutomationTest {
                id: object
                    .get("id")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| "`id` is required".to_string())?,
            },
            "backup.status" => ClientMessage::BackupStatus,
            "backup.now" => ClientMessage::BackupNow,
            "backup.configure" => ClientMessage::BackupConfigure {
                enabled: object.get("enabled").and_then(Value::as_bool).ok_or("Missing enabled")?,
                time: required(object, "time")?,
                days: object.get("days").and_then(Value::as_array).ok_or("Missing days")?.iter().map(|v| v.as_str().map(str::to_string).ok_or("Invalid backup day")).collect::<Result<Vec<_>, _>>()?,
                keep: object.get("keep").and_then(Value::as_u64).ok_or("Missing keep")?,
                folder: required(object, "folder")?,
                max_size: object.get("max_size").and_then(Value::as_u64).ok_or("Missing max_size")?,
                password: required(object, "password")?,
            },
            "update.status" => ClientMessage::UpdateStatus,
            "update.install" => ClientMessage::UpdateInstall,
            "provider.reach" => ClientMessage::ProviderReach {
                provider: required(object, "provider")?,
                base_url: field(object, "base_url").unwrap_or_default().to_string(),
                api_key: field(object, "api_key").unwrap_or_default().to_string(),
            },
            "provider.save" => ClientMessage::ProviderSave {
                provider: required(object, "provider")?,
                base_url: field(object, "base_url").unwrap_or_default().to_string(),
                api_key: field(object, "api_key").unwrap_or_default().to_string(),
                create: object.get("create").map(|value| value.as_bool().ok_or("The operator must send the provider creation flag as true or false; no provider was saved.")).transpose()?.unwrap_or(false),
            },
            "session.grants" => ClientMessage::SessionGrants {
                session_id: required(object, "session_id")?,
            },
            "session.events" => ClientMessage::SessionEvents {
                session_id: required(object, "session_id")?,
                from_seq: object.get("from_seq").and_then(Value::as_u64),
            },
            "chronicle.steps" => ClientMessage::ChronicleSteps {
                session_id: required(object, "session_id")?,
                from_seq: object.get("from_seq").and_then(Value::as_u64),
                limit: object.get("limit").and_then(Value::as_u64),
                gaps: object.get("gaps").and_then(Value::as_bool).unwrap_or(false),
            },
            "chronicle.event" => ClientMessage::ChronicleEvent {
                session_id: required(object, "session_id")?,
                seq: object.get("seq").and_then(Value::as_u64).ok_or_else(|| "`chronicle.event` needs `seq`, the number of the event to read.".to_string())?,
            },
            "rebel.on" => ClientMessage::RebelOn { session_id: required(object, "session_id")?, typed: required(object, "typed")? },
            "mode.set" => ClientMessage::ModeSet {
                session_id: required(object, "session_id")?,
                mode: required(object, "mode")?,
                activate: optional_flag(object, "activate", true)?,
            },
            "mcp.network" => ClientMessage::McpNetwork { action: required(object, "action")?, value: object.get("value").and_then(Value::as_str).unwrap_or("").to_string() },
            "mcp" => {
                let raw = required(object, "action")?;
                ClientMessage::Mcp {
                    action: McpAction::parse(&raw)
                        .ok_or_else(|| format!("`{raw}` is not an mcp action"))?,
                }
            }
            "store" => ClientMessage::StoreCall {
                store: required(object, "store")?,
                action: required(object, "action")?,
                args: object
                    .get("args")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default(),
            },
            other => {
                return Err(format!(
                    "`{other}` is not a message type this daemon answers. This daemon is version \
                     {}. A daemon still running from an older build is the usual reason a message \
                     type is unknown - restart it with `resolute daemon stop` and `resolute \
                     daemon start` so both ends are the same build.",
                    env!("CARGO_PKG_VERSION")
                ));
            }
        })
    }
}

impl ServerMessage {
    pub fn to_json(&self) -> Value {
        match self {
            ServerMessage::Attached {
                session_id,
                role,
                state,
            } => json!({
                "type": "attached",
                "session_id": session_id,
                "role": role.as_str(),
                "state": state,
            }),
            ServerMessage::Event { session_id, event } => {
                json!({"type": "event", "session_id": session_id, "event": event})
            }
            ServerMessage::Output { session_id, bytes } => json!({
                "type": "output",
                "session_id": session_id,
                "bytes": to_hex(bytes),
            }),
            ServerMessage::TerminalPreamble { session_id, bytes } => json!({
                "type": "terminal.preamble",
                "session_id": session_id,
                "bytes": to_hex(bytes),
            }),
            ServerMessage::Closed {
                session_id,
                state,
                reason,
            } => json!({
                "type": "closed",
                "session_id": session_id,
                "state": state,
                "reason": reason,
            }),
            ServerMessage::PermRequest {
                session_id,
                call_id,
                tool,
                summary,
                whole,
                classification,
                sandbox,
                grant_scope,
                folder_scope,
                facts,
                details,
                kind,
                heading,
                confirm,
                needs_user_password,
            } => { let mut frame = json!({
                "type": "perm.request",
                "confirm": confirm,
                "needs_user_password": needs_user_password,
                "session_id": session_id,
                "call_id": call_id,
                "tool": tool,
                "summary": summary,
                "whole": whole,
                "classification": classification,
                "sandbox": sandbox,
                "grant_scope": grant_scope,
                "folder_scope": folder_scope,
                "facts": facts,
                "details": details,
                "kind": kind,
                "heading": heading,
            }); if *needs_user_password { frame["needs"] = json!("user_password"); } frame },
            ServerMessage::Reminder {
                event_id,
                title,
                location,
                fires_at,
                starts_at,
                snooze_lead,
                made_by_session,
                written_by_session,
            } => json!({
                "type": "reminder",
                "event_id": event_id,
                "title": crate::sandbox::redaction::kept_back_by_the_daemon(title),
                "location": crate::sandbox::redaction::kept_back_by_the_daemon(location),
                "fires_at": fires_at,
                "starts_at": starts_at,
                "snooze_lead": snooze_lead,
                "made_by_session": made_by_session,
                "written_by_session": written_by_session,
            }),
            ServerMessage::PermResolved {
                session_id,
                call_id,
                answer,
                settled_by,
            } => json!({
                "type": "perm.resolved",
                "session_id": session_id,
                "call_id": call_id,
                "answer": answer.as_str(),
                "settled_by": settled_by,
            }),
            ServerMessage::State { session_id, state } => {
                json!({"type": "state", "session_id": session_id, "state": state})
            }
            ServerMessage::Changed { session_id } => {
                json!({"type": "session.changed", "session_id": session_id})
            }
            ServerMessage::SessionsChanged => json!({"type": "sessions.changed"}),
            ServerMessage::StoreChanged { store } => {
                json!({"type": "store.changed", "store": store})
            }
            ServerMessage::DaemonRestart { restart } => {
                let mut wire = restart.as_object().cloned().unwrap_or_default();
                wire.extend(json!({"type": "daemon.restart"}).as_object().unwrap().clone());
                Value::Object(wire)
            },
            ServerMessage::SettingsChanged { keys, revision } => match revision {
                Some(revision) => json!({"type": "settings.changed", "keys": keys, "revision": revision}),
                None => json!({"type": "settings.changed", "keys": keys}),
            },
            ServerMessage::ProjectChanged { project_path } => {
                json!({"type": "project.changed", "project_path": project_path})
            }
            ServerMessage::DeviceSeen { device, label, network } => {
                json!({"type": "device.seen", "device": device, "label": label, "network": network})
            }
            ServerMessage::BackupNotice { status } => json!({"type": "backup.notice", "status": status}),
            ServerMessage::UpdateAvailable { version, current } => {
                json!({"type": "update.available", "version": version, "current": current})
            }
            ServerMessage::Reply { data } => json!({"type": "reply", "data": data}),
            ServerMessage::Error { message } => json!({
                "type": "error",
                "message": crate::sandbox::redaction::kept_back_by_the_daemon(message),
            }),
            ServerMessage::Notice { message } => json!({"type": "notice", "message": crate::sandbox::redaction::kept_back_by_the_daemon(message)}),
            ServerMessage::TextDelta { session_id, text, reset } => json!({"type": "text.delta", "session_id": session_id, "text": crate::sandbox::redaction::kept_back_by_the_daemon(text), "reset": reset}),
            ServerMessage::SessionNotice { session_id, message } => json!({"type": "notice", "session_id": session_id, "message": crate::sandbox::redaction::kept_back_by_the_daemon(message)}),
            ServerMessage::Said { session_id, text, answer_is_secret, kind, input_id } => { let mut value = json!({
                "type": "said",
                "session_id": session_id,
                "text": crate::sandbox::redaction::kept_back_by_the_daemon(text),
                "answer_is_secret": answer_is_secret,
            });
                if let Some(kind) = kind { value["kind"] = json!(kind); }
                if let Some(input_id) = input_id { value["input_id"] = json!(input_id); }
                value
            },
        }
    }

    pub fn parse(line: &str) -> Result<ServerMessage, String> {
        let value: Value =
            serde_json::from_str(line.trim()).map_err(|e| format!("not JSON: {e}"))?;
        let object = value.as_object().ok_or("a message must be a JSON object")?;
        let kind = required(object, "type")?;
        Ok(match kind.as_str() {
            "attached" => {
                let raw = required(object, "role")?;
                ServerMessage::Attached {
                    session_id: required(object, "session_id")?,
                    role: Role::parse(&raw).ok_or_else(|| format!("`{raw}` is not a role"))?,
                    state: required(object, "state")?,
                }
            }
            "event" => ServerMessage::Event {
                session_id: required(object, "session_id")?,
                event: object.get("event").cloned().ok_or("Missing event payload. Restart the client and daemon with the same build.")?,
            },
            "output" => ServerMessage::Output {
                session_id: required(object, "session_id")?,
                bytes: from_hex(&required(object, "bytes")?)?,
            },
            "terminal.preamble" => ServerMessage::TerminalPreamble {
                session_id: required(object, "session_id")?,
                bytes: from_hex(&required(object, "bytes")?)?,
            },
            "closed" => ServerMessage::Closed {
                session_id: required(object, "session_id")?,
                state: required(object, "state")?,
                reason: required(object, "reason")?,
            },
            "reminder" => ServerMessage::Reminder {
                event_id: number_field(object, "event_id")?,
                title: required(object, "title")?,
                location: required(object, "location")?,
                fires_at: number_field(object, "fires_at")?,
                starts_at: number_field(object, "starts_at")?,
                snooze_lead: match object.get("snooze_lead") { Some(Value::Null) => None, Some(value) => Some(value.as_i64().ok_or("Invalid snooze lead. Restart the client and daemon with the same build.")?), None => return Err("Missing snooze lead. Restart the client and daemon with the same build.".into()) },
                made_by_session: object.get("made_by_session").and_then(Value::as_str).map(str::to_string),
                written_by_session: object.get("written_by_session").and_then(Value::as_str).map(str::to_string),
            },
            "perm.request" => ServerMessage::PermRequest {
                session_id: required(object, "session_id")?,
                call_id: required(object, "call_id")?,
                tool: required(object, "tool")?,
                summary: required(object, "summary")?,
                whole: required(object, "whole")?,
                classification: required(object, "classification")?,
                sandbox: required(object, "sandbox")?,
                grant_scope: required(object, "grant_scope")?,
                folder_scope: field(object, "folder_scope").unwrap_or_default().to_string(),
                facts: object.get("facts").and_then(Value::as_array).ok_or("Missing or invalid facts. Restart the client and daemon with the same build.")?.iter().map(|value| value.as_str().map(str::to_string).ok_or("Question items must be text. Restart the client and daemon with the same build.")).collect::<Result<Vec<_>, _>>()?,
                details: object.get("details").and_then(Value::as_array).ok_or("Missing or invalid details. Restart the client and daemon with the same build.")?.iter().map(|value| value.as_str().map(str::to_string).ok_or("Question items must be text. Restart the client and daemon with the same build.")).collect::<Result<Vec<_>, _>>()?,
                kind: required(object, "kind")?,
                heading: required(object, "heading")?,
                needs_user_password: object.get("needs_user_password").and_then(Value::as_bool).unwrap_or(false),
                confirm: object.get("confirm").and_then(Value::as_bool).ok_or("Missing or invalid confirm. Restart the client and daemon with the same build.")?,
            },
            "perm.resolved" => {
                let raw = required(object, "answer")?;
                ServerMessage::PermResolved {
                    settled_by: object.get("settled_by").and_then(Value::as_str).unwrap_or("unknown settlement source").to_string(),
                    session_id: required(object, "session_id")?,
                    call_id: required(object, "call_id")?,
                    answer: Answer::parse(&raw)
                        .ok_or_else(|| format!("`{raw}` is not a decision"))?,
                }
            }
            "state" => ServerMessage::State {
                session_id: required(object, "session_id")?,
                state: required(object, "state")?,
            },
            "session.changed" => ServerMessage::Changed {
                session_id: required(object, "session_id")?,
            },
            "sessions.changed" => ServerMessage::SessionsChanged,
            "store.changed" => ServerMessage::StoreChanged {
                store: required(object, "store")?,
            },
            "project.changed" => ServerMessage::ProjectChanged {
                project_path: required(object, "project_path")?,
            },
            "device.seen" => ServerMessage::DeviceSeen {
                device: required(object, "device")?,
                label: required(object, "label")?,
                network: required(object, "network")?,
            },
            "backup.notice" => ServerMessage::BackupNotice { status: object.get("status").cloned().ok_or("Missing backup status")? },
            "update.available" => ServerMessage::UpdateAvailable {
                version: required(object, "version")?,
                current: required(object, "current")?,
            },
            "daemon.restart" => {
                let mut restart = Value::Object(object.clone());
                restart.as_object_mut().unwrap().remove("type");
                ServerMessage::DaemonRestart { restart }
            },
            "settings.changed" => ServerMessage::SettingsChanged {
                keys: object.get("keys").and_then(Value::as_array).ok_or("Missing or invalid keys. Restart the client and daemon with the same build.")?.iter().map(|value| value.as_str().map(str::to_string).ok_or("Setting keys must be text. Restart the client and daemon with the same build.")).collect::<Result<Vec<_>, _>>()?,
                revision: match object.get("revision") {
                    None | Some(Value::Null) => None,
                    Some(given) => Some(given.as_str().map(str::to_string).ok_or("A settings revision must be text. Restart the client and daemon with the same build.")?),
                },
            },
            "reply" => ServerMessage::Reply {
                data: object.get("data").cloned().ok_or("Missing reply payload. Restart the client and daemon with the same build.")?,
            },
            "error" => ServerMessage::Error {
                message: required(object, "message")?,
            },
            "text.delta" => ServerMessage::TextDelta {
                session_id: required(object, "session_id")?,
                text: required(object, "text")?,
                reset: object.get("reset").and_then(Value::as_bool).ok_or("Missing reset")?,
            },
            "notice" if object.get("session_id").is_some() => ServerMessage::SessionNotice {
                session_id: required(object, "session_id")?,
                message: required(object, "message")?,
            },
            "notice" => ServerMessage::Notice {
                message: required(object, "message")?,
            },
            "said" => ServerMessage::Said {
                input_id: object.get("input_id").and_then(Value::as_str).map(str::to_string), kind: object.get("kind").and_then(Value::as_str).map(str::to_string),
                session_id: required(object, "session_id")?,
                text: required(object, "text")?,
                answer_is_secret: object.get("answer_is_secret").and_then(Value::as_bool).ok_or("Missing or invalid answer_is_secret. Restart the client and daemon with the same build.")?,
            },
            other => {
                return Err(format!(
                    "`{other}` is not a message type this build understands. This build is \
                     version {}. A daemon of a different version is the usual reason a reply is \
                     unknown - restart it with `resolute daemon stop` and `resolute daemon start` \
                     so both ends are the same build.",
                    env!("CARGO_PKG_VERSION")
                ));
            }
        })
    }
}

pub fn a_message_that_could_not_be_read(why: &str) -> String {
    let said = why.trim_end();
    let ends_the_sentence = said.ends_with('.') || said.ends_with('!') || said.ends_with('?');
    match ends_the_sentence {
        true => format!("Malformed message: {said}"),
        false => format!("Malformed message: {said}."),
    }
}

pub(crate) fn reported_terminal(line: &str) -> Result<Option<bool>, String> {
    let value: Value = serde_json::from_str(line).map_err(|error| format!("not JSON: {error}"))?;
    if !matches!(value.get("type").and_then(Value::as_str), Some("session.start" | "session.attach")) {
        return Ok(None);
    }
    match value.get("terminal") {
        None => Ok(Some(false)),
        Some(Value::Bool(terminal)) => Ok(Some(*terminal)),
        _ => Err("The attaching client must report terminal as true or false. Update the client and retry; nothing was attached or started.".into()),
    }
}

pub fn fields_not_read(line: &str) -> Vec<String> {
    let Ok(sent) = serde_json::from_str::<Value>(line.trim()) else {
        return Vec::new();
    };
    let Some(sent) = sent.as_object() else {
        return Vec::new();
    };
    let Ok(message) = ClientMessage::parse(line) else {
        return Vec::new();
    };
    let read = message.to_json();
    let mut ignored: Vec<String> = sent
        .iter()
        .filter(|(name, value)| {
            read.get(name.as_str()).is_none()
                && name.as_str() != super::project_ids::PROJECT_ID
                && !(name.as_str() == "terminal" && matches!(message, ClientMessage::SessionStart { .. } | ClientMessage::SessionAttach { .. }))
                && !matches!(value, Value::Null)
                && value.as_str() != Some("")
                && value.as_array().is_none_or(|held| !held.is_empty())
        })
        .map(|(name, _)| name.clone())
        .collect();
    ignored.sort();
    ignored
}

pub const IGNORED_FIELDS: &str = "ignored_fields";

pub fn encode(message: &Value) -> String {
    format!("{message}\n")
}

#[cfg(test)]
mod tests {
    #[test]
    fn input_identifiers_round_trip_and_legacy_frames_remain_valid() {
        let input = ClientMessage::Input { session_id: "s_identity".into(), text: "same text".into(), input_id: Some("page-copy-2".into()) };
        assert_eq!(ClientMessage::parse(&input.to_json().to_string()).unwrap(),input);
        let said = ServerMessage::Said { session_id:"s_identity".into(), text:"Message not sent".into(), answer_is_secret:false, kind:Some("input_not_sent".into()), input_id:Some("page-copy-2".into()) };
        assert_eq!(ServerMessage::parse(&said.to_json().to_string()).unwrap(),said);
        for invalid in [json!(""),json!("x".repeat(129)),json!("line\nbreak"),json!("daemon:reserved"),json!(12),Value::Null] {
            assert!(ClientMessage::parse(&json!({"type":"input","session_id":"s_identity","text":"same text","input_id":invalid}).to_string()).is_err());
        }
        let legacy = ClientMessage::parse(r#"{"type":"input","session_id":"s_identity","text":"same text"}"#).unwrap();
        assert!(matches!(legacy,ClientMessage::Input { input_id:None,.. }));
    }

    #[test]
    fn an_error_frame_carries_its_reason_beside_its_message() {
        let frame = super::with_a_reason(ServerMessage::Error { message: "said".into() }.to_json(), super::REFUSED_CONNECTION);
        let line = super::encode(&frame);
        assert_eq!(super::the_reason_on(line.trim_end()), Some(super::REFUSED_CONNECTION.to_string()));
        assert!(matches!(ServerMessage::parse(line.trim_end()), Ok(ServerMessage::Error { message }) if message == "said"), "a client that knows no reason could not read the message");
    }

    #[test]
    fn hex_that_is_not_ascii_is_refused_not_sliced() {
        for text in ["\u{20ac}\u{20ac}", "a\u{e9}b", "0\u{20ac}0", "+1", "-1", "zz"] {
            assert!(std::panic::catch_unwind(|| super::from_hex(text)).is_ok_and(|read| read.is_err()), "{text:?} was not refused cleanly");
        }
        assert_eq!(super::from_hex("00ffA0"), Ok(vec![0, 255, 160]));
    }

    #[test]
    fn an_answer_carries_back_the_number_of_the_question_it_answers_and_an_older_pages_carries_none() {
        let named = r#"{"type":"answer","session_id":"s_one","text":"yes","secret":false,"question":3}"#;
        let parsed = ClientMessage::parse(named);
        assert!(
            matches!(parsed, Ok(ClientMessage::Answer { question: Some(3), .. })),
            "the number of the question an answer was typed for is not read: {parsed:?}"
        );
        assert!(fields_not_read(named).is_empty(), "the daemon does not read every field of {named}: {:?}", fields_not_read(named));
        let older = r#"{"type":"answer","session_id":"s_one","text":"yes","secret":false}"#;
        let parsed = ClientMessage::parse(older).expect("an answer from an older page is read");
        assert!(matches!(parsed, ClientMessage::Answer { question: None, .. }), "an older page's answer was given a question: {parsed:?}");
        assert!(parsed.to_json().get("question").is_none(), "an answer naming no question is sent on naming one: {}", parsed.to_json());
        let wrong = r#"{"type":"answer","session_id":"s_one","text":"yes","secret":false,"question":"3"}"#;
        assert!(ClientMessage::parse(wrong).is_err(), "a question number that is not a number was read as no question");
    }

    #[test]
    fn a_grant_is_revoked_by_the_id_the_grants_reply_gave_it() {
        let listed = crate::cli::grants_cmd::the_grant_id_as_listed(12);
        let line = serde_json::json!({"type": "grant.revoke", "session_id": "s_one", "grant_id": listed}).to_string();
        let parsed = ClientMessage::parse(&line);
        assert!(
            matches!(parsed, Ok(ClientMessage::GrantRevoke { ref grant_id, .. }) if grant_id == "12"),
            "a grant id sent back exactly as session.grants gave it was refused: {line} -> {parsed:?}"
        );
        let spelled = ClientMessage::parse(r#"{"type":"grant.revoke","session_id":"s_one","grant_id":"12"}"#);
        assert!(matches!(spelled, Ok(ClientMessage::GrantRevoke { ref grant_id, .. }) if grant_id == "12"), "control: {spelled:?}");
        for line in [
            r#"{"type":"grant.revoke","session_id":"s_one","grant_id":1.5}"#,
            r#"{"type":"grant.revoke","session_id":"s_one","grant_id":-3}"#,
            r#"{"type":"grant.revoke","session_id":"s_one"}"#,
        ] {
            assert!(ClientMessage::parse(line).is_err(), "{line} was accepted");
        }
    }

    #[test]
    fn a_setting_sent_as_a_number_or_left_out_is_refused_not_cleared() {
        for line in [
            r#"{"type":"setting.set","key":"dashboard.port","value":8080}"#,
            r#"{"type":"setting.set","key":"dashboard.port","value":true}"#,
            r#"{"type":"setting.set","key":"dashboard.port"}"#,
            r#"{"type":"secret.set","key":"model.api_key","value":null}"#,
        ] {
            let parsed = ClientMessage::parse(line);
            assert!(parsed.is_err(), "{line} was taken as {parsed:?}");
        }
        let cleared = ClientMessage::parse(r#"{"type":"setting.set","key":"dashboard.port","value":""}"#);
        assert!(
            matches!(cleared, Ok(ClientMessage::SettingSet { ref value, .. }) if value.is_empty()),
            "the control: an empty string still clears: {cleared:?}"
        );
    }

    #[test]
    fn an_error_frame_does_not_carry_a_secret_the_daemon_was_told_to_keep_back() {
        const SECRET: &str = "tk-or-v1-on-the-wire-9042";
        const LATER: &str = "tk-or-v1-typed-later-7741";
        const PATH: &str = "/home/operator/.resolute/secrets.toml";
        let _kept = crate::sandbox::redaction::kept_back_for_a_test();
        crate::sandbox::redaction::daemon_keeps_back(
            crate::sandbox::redaction::Redactor::new().with_known("model.api_key", SECRET),
        );

        let before = ServerMessage::Error {
            message: format!("{LATER} was refused"),
        }
        .to_json();
        assert!(
            before["message"].as_str().expect("a message").contains(LATER),
            "the control failed: a value the daemon was never told about was kept \
             back anyway, so nothing below distinguishes a redactor from a shredder"
        );

        crate::sandbox::redaction::daemon_keeps_back(
            crate::sandbox::redaction::Redactor::new()
                .with_known("model.api_key", SECRET)
                .with_known("providers.openai.api_key", LATER),
        );
        let notice = ServerMessage::Notice { message: format!("The reminder `{LATER}` was refused") }.to_json();
        assert!(!notice.to_string().contains(LATER), "{notice}");
        let reminder = ServerMessage::Reminder {
            event_id: 1, title: LATER.into(), location: SECRET.into(), fires_at: 1, starts_at: 2,
            snooze_lead: None, made_by_session: None, written_by_session: None,
        }.to_json();
        assert!(!reminder.to_string().contains(LATER) && !reminder.to_string().contains(SECRET), "{reminder}");
        let ordinary = ServerMessage::Reminder {
            event_id: 2, title: "ordinary reminder".into(), location: "ordinary room".into(), fires_at: 1, starts_at: 2,
            snooze_lead: None, made_by_session: None, written_by_session: None,
        }.to_json();
        assert_eq!(ordinary["title"], "ordinary reminder");
        assert_eq!(ordinary["location"], "ordinary room");
        let after = ServerMessage::Error {
            message: format!("{LATER} was refused"),
        }
        .to_json();
        assert!(
            !after["message"].as_str().expect("a message").contains(LATER),
            "a credential stored after the daemon started still reaches the page on \
             an error frame, because what the daemon keeps back was read once at \
             boot and never again"
        );

        let said = ServerMessage::Error {
            message: format!("{PATH} cannot be written: the key {SECRET} was refused"),
        }
        .to_json();
        let on_the_wire = said["message"].as_str().expect("a message");

        assert!(
            on_the_wire.contains(PATH),
            "the path the operator needs in order to fix this was taken out with the \
             secret; a refusal that names no file is a wall: {on_the_wire}"
        );
        assert!(
            !on_the_wire.contains(SECRET),
            "a credential the daemon was told to keep back went out on an error \
             frame, which the page renders verbatim: {on_the_wire}"
        );
    }

    use super::*;

    #[test]
    fn a_field_sent_with_the_wrong_kind_is_refused_without_its_value() {
        let mut object = Map::new();
        object.insert("password".into(), serde_json::json!(48151623));
        let refused = required(&object, "password").unwrap_err();
        assert!(refused.contains("a number") && !refused.contains("48151623"), "{refused}");
        object.insert("password".into(), serde_json::json!({"held": "plain-secret-text"}));
        let refused = required(&object, "password").unwrap_err();
        assert!(refused.contains("an object") && !refused.contains("plain-secret-text"), "{refused}");
        object.insert("password".into(), serde_json::json!("plain-secret-text"));
        assert_eq!(required(&object, "password").unwrap(), "plain-secret-text");
        object.insert("value".into(), serde_json::json!({"api_key": "plain-secret-text"}));
        let refused = a_value_written_as_text(&object).unwrap_err();
        assert!(refused.contains("an object") && !refused.contains("plain-secret-text"), "{refused}");
        object.insert("detach".into(), serde_json::json!("plain-secret-text"));
        let refused = a_flag(&object, "detach").unwrap_err();
        assert!(refused.contains("text") && !refused.contains("plain-secret-text"), "{refused}");
    }

    #[test]
    fn a_field_this_daemon_does_not_read_is_named_and_the_message_still_goes_through() {
        let newer = r#"{"type":"perm.decide","session_id":"s_1","call_id":"c1","answer":"y","operator":"somebody else","why_now":"later"}"#;
        assert!(ClientMessage::parse(newer).is_ok(), "a newer client's message was refused");
        assert_eq!(fields_not_read(newer), vec!["operator".to_string(), "why_now".to_string()]);
        let mistyped = r#"{"type":"session.start","project_path":"/p","model":"m","task":5,"mode":"plan"}"#;
        assert_eq!(fields_not_read(mistyped), vec!["task".to_string()], "a field sent in a shape the daemon cannot read was not named");
        let plain = r#"{"type":"session.start","project_path":"/p","model":"m","task":"","skills":[],"agent":null}"#;
        assert!(fields_not_read(plain).is_empty(), "an empty or absent value was named as ignored: {:?}", fields_not_read(plain));
        assert!(fields_not_read("not json").is_empty());
    }

    #[test]
    fn every_client_message_survives_a_round_trip() {
        let messages = vec![
            ClientMessage::SessionStart {
                project_path: "/p".into(),
                model: "z-ai/glm-5.2".into(),
                detach: true,
                task: None,
                asked: Asked::default(),
                resume: None,
            },
            ClientMessage::SessionStart {
                project_path: "/p".into(),
                model: String::new(),
                detach: true,
                task: Some("look".into()),
                resume: Some("s_0123456789abcdef".into()),
                asked: Asked {
                    mode: Some("hardening".into()),
                    yes_fs_read: vec!["src/**".into(), "docs/*.md".into()],
                    skills: vec!["debug-flow".into()],
                    agent: Some("scout".into()),
                    max_turns: Some(3),
                    timeout_sec: Some(90),
                },
            },
            ClientMessage::SessionAttach {
                session_id: "s_1".into(),
                view: View::Events,
                cols: 120,
                rows: 40,
            },
            ClientMessage::Answer {
                session_id: "s_1".into(),
                text: "y".into(),
                secret: true,
                question: Some(2),
            },
            ClientMessage::Input {
                input_id: None, session_id: "s_1".into(),
                text: "hello".into(),
            },
            ClientMessage::Dashboard,
            ClientMessage::AgentSessions {
                agent: "scout".into(),
            },
            ClientMessage::Keys {
                session_id: "s_1".into(),
                bytes: vec![0x1b, b'[', b'A', 0x00, 0xff],
                typed: true,
            },
            ClientMessage::Resize {
                session_id: "s_1".into(),
                cols: 200,
                rows: 60,
            },
            ClientMessage::PermDecide {
                session_id: "s_1".into(),
                call_id: "c1".into(),
                answer: Answer::Session,
                typed: None,
                reason: Some("the tests only read".into()),
            },
            ClientMessage::Detach {
                session_id: "s_1".into(),
            },
            ClientMessage::TurnStop {
                session_id: "s_1".into(),
            },
            ClientMessage::ControlTake {
                session_id: "s_1".into(),
            },
            ClientMessage::End {
                session_id: "s_1".into(),
            },
            ClientMessage::Kill {
                session_id: "s_1".into(),
                force: true,
                reason: None,
            },
            ClientMessage::Kill {
                session_id: "s_1".into(),
                force: false,
                reason: Some("it was looping".into()),
            },
            ClientMessage::GrantRevoke {
                session_id: "s_1".into(),
                grant_id: "7".into(),
            },
            ClientMessage::List { all: true },
            ClientMessage::Status {
                session_id: "s_1".into(),
            },
            ClientMessage::Version,
            ClientMessage::DaemonStatus,
            ClientMessage::Latest {
                project_path: "/p".into(),
            },
            ClientMessage::ProjectMove {
                project_path: "/p".into(),
                to: "/q".into(),
                password: "typed".into(),
            },
            ClientMessage::ProjectCopyNew {
                path: "/p".into(),
                name: "Two".into(),
            },
            ClientMessage::ProjectAccept {
                project_id: "0123456789abcdef0123456789abcdef".into(),
                project_path: "/p".into(),
                identity: "f1:2:-".into(),
                password: "typed".into(),
            },
        ];
        for message in messages {
            let line = encode(&message.to_json());
            assert!(line.ends_with('\n'), "framing requires a trailing newline");
            assert_eq!(
                line.matches('\n').count(),
                1,
                "a message is exactly one line"
            );
            assert_eq!(ClientMessage::parse(&line).unwrap(), message);
            assert!(fields_not_read(&line).is_empty(), "a field the daemon reads is named as ignored: {line}");
        }
    }

    #[test]
    fn a_permission_request_says_what_kind_of_question_it_is() {
        let asked = ServerMessage::PermRequest { needs_user_password: false,
            session_id: "s_1".into(),
            call_id: "c1".into(),
            tool: "Bash".into(),
            summary: "make".into(),
            whole: "make".into(),
            classification: String::new(),
            sandbox: String::new(),
            grant_scope: "Bash".into(),
            folder_scope: String::new(),
            facts: vec!["Killed by: the sandbox's syscall filter (SIGSYS)".into()],
            details: Vec::new(),
            kind: "waiver".into(),
            heading: String::new(),
            confirm: false,
        };
        let wire = asked.to_json();
        assert!(wire.get("needs").is_none());
        let mut password = asked.clone();
        if let ServerMessage::PermRequest { needs_user_password, .. } = &mut password { *needs_user_password = true; }
        assert_eq!(password.to_json()["needs"],"user_password");
        assert_eq!(wire["kind"], "waiver", "the frame does not say it asks for a waiver: {wire}");
        assert_eq!(ServerMessage::parse(&wire.to_string()).unwrap(), asked);
        let mut incomplete = wire.clone();
        incomplete.as_object_mut().unwrap().remove("kind");
        assert!(ServerMessage::parse(&incomplete.to_string()).is_err());
        let waiver = crate::cli::ui::permission::Prompt::ConfinementWaiver { tool: "Bash".into(), summary: "make".into() };
        assert_eq!(waiver.question_kind(), "waiver");
    }

    #[test]
    fn every_server_message_survives_a_round_trip() {
        let messages = vec![
            ServerMessage::Attached {
                session_id: "s_1".into(),
                role: Role::ReadOnly,
                state: "running".into(),
            },
            ServerMessage::Event {
                session_id: "s_1".into(),
                event: json!({"seq": 4, "type": "model_turn"}),
            },
            ServerMessage::Output {
                session_id: "s_1".into(),
                bytes: b"\x1b[38;2;16;38;62mRESOLUTE\x1b[0m".to_vec(),
            },
            ServerMessage::TerminalPreamble {
                session_id: "s_1".into(),
                bytes: b"\x1b[?2004hMode none".to_vec(),
            },
            ServerMessage::Closed {
                session_id: "s_1".into(),
                state: "detached".into(),
                reason: "client disconnected".into(),
            },
            ServerMessage::PermRequest { needs_user_password: false,
                session_id: "s_1".into(),
                call_id: "c1".into(),
                tool: "Bash".into(),
                summary: "rm build/".into(),
                whole: "rm -rf ./build".into(),
                classification: "write".into(),
                sandbox: "./build/**".into(),
                grant_scope: "Bash for this session".into(),
                folder_scope: String::new(),
                facts: vec!["Bash  rm -rf ./build".into()],
                details: vec!["CLASSIFICATION BREAKDOWN".into(), "  Tool              Bash".into()],
                kind: "single".into(),
                heading: String::new(),
                confirm: false,
            },
            ServerMessage::Said { input_id: None, kind: None,
                session_id: "s_1".into(),
                text: "Modes: deep-reasoning".into(),
                answer_is_secret: false,
            },
            ServerMessage::Said { input_id: None, kind: None,
                session_id: "s_1".into(),
                text: "API key:".into(),
                answer_is_secret: true,
            },
            ServerMessage::PermResolved {
                session_id: "s_1".into(),
                call_id: "c1".into(),
                answer: Answer::Deny,
                settled_by: "operator".into(),
            },
            ServerMessage::State {
                session_id: "s_1".into(),
                state: "waiting_permission".into(),
            },
            ServerMessage::Changed {
                session_id: "s_1".into(),
            },
            ServerMessage::SessionsChanged,
            ServerMessage::StoreChanged {
                store: "prompts".into(),
            },
            ServerMessage::SettingsChanged {
                keys: vec!["model.id".into()],
                revision: Some("00000000000000ab".into()),
            },
            ServerMessage::Reply {
                data: json!({"sessions": []}),
            },
            ServerMessage::Error {
                message: "Session s_9 is terminal (killed). Cannot attach.".into(),
            },
        ];
        for message in messages {
            let line = encode(&message.to_json());
            assert_eq!(line.matches('\n').count(), 1);
            assert_eq!(ServerMessage::parse(&line).unwrap(), message);
        }
    }

    #[test]
    fn a_payload_containing_a_newline_cannot_forge_a_frame() {
        let message = ClientMessage::Input {
            input_id: None, session_id: "s_1".into(),
            text: "line one\nline two".into(),
        };
        let line = encode(&message.to_json());
        assert_eq!(
            line.matches('\n').count(),
            1,
            "the embedded newline escaped its string"
        );
        assert_eq!(ClientMessage::parse(&line).unwrap(), message);
    }

    #[test]
    fn both_spellings_of_a_decision_parse_because_both_are_written() {
        assert_eq!(Answer::parse("y"), Some(Answer::Once));
        assert_eq!(Answer::parse("yes"), Some(Answer::Once));
        assert_eq!(Answer::parse("n"), Some(Answer::Deny));
        assert_eq!(Answer::parse("no"), Some(Answer::Deny));
        assert_eq!(Answer::parse("s"), Some(Answer::Session));
        assert_eq!(Answer::parse("always"), Some(Answer::Always));
        assert_eq!(Answer::parse("p"), Some(Answer::Always));
        assert_eq!(Answer::Always.as_str(), "always");
        assert_eq!(Answer::parse("SESSION"), Some(Answer::Session));
        assert_eq!(Answer::parse("f"), Some(Answer::Folder));
        assert_eq!(Answer::parse("Folder"), Some(Answer::Folder));
        assert_eq!(Answer::Folder.as_str(), "folder");
    }

    #[test]
    fn a_question_from_a_daemon_that_sends_no_folder_scope_still_parses() {
        let line = r#"{"type":"perm.request","session_id":"s_1","call_id":"c1","tool":"Write","summary":"./a.txt","whole":"./a.txt","classification":"write","sandbox":"./a.txt","grant_scope":"write:./a.txt","facts":[],"details":[],"kind":"single","heading":"","confirm":false}"#;
        let Ok(ServerMessage::PermRequest { grant_scope, folder_scope, .. }) = ServerMessage::parse(line) else {
            panic!("a question without a folder scope was refused");
        };
        assert_eq!(grant_scope, "write:./a.txt");
        assert_eq!(folder_scope, "");
        let carried = line.replace(r#""confirm":false"#, r#""confirm":false,"folder_scope":"write:./*""#);
        let Ok(ServerMessage::PermRequest { folder_scope, .. }) = ServerMessage::parse(&carried) else {
            panic!("the control failed: a question with a folder scope was refused");
        };
        assert_eq!(folder_scope, "write:./*");
    }

    #[test]
    fn the_folder_decision_is_recognized_and_unknown_decisions_are_refused() {
        for (raw, expected) in [("", None), ("maybe", None), ("a", None), ("p", Some(Answer::Always)), ("d", None), ("ok", None)] {
            assert_eq!(Answer::parse(raw), expected, "`{raw}` parsed as the wrong decision");
        }
        let line = r#"{"type":"perm.decide","session_id":"s_1","call_id":"c1","answer":"maybe"}"#;
        let err = ClientMessage::parse(line).unwrap_err();
        assert!(err.contains("not a decision"), "{err}");
    }

    #[test]
    fn a_switch_sent_as_a_string_is_refused_rather_than_read_as_off() {
        let err = ClientMessage::parse(r#"{"type":"kill","session_id":"s_1","force":"true"}"#).unwrap_err();
        assert!(err.contains("force") && err.contains("true or false"), "{err}");
        assert!(ClientMessage::parse(r#"{"type":"kill","session_id":"s_1","force":true}"#).is_ok(), "the control");
        assert!(ClientMessage::parse(r#"{"type":"kill","session_id":"s_1"}"#).is_ok(), "the control: absent is off");
    }

    #[test]
    fn a_required_field_of_the_wrong_type_is_not_called_missing() {
        let err = ClientMessage::parse(r#"{"type":"session.attach","session_id":7}"#).unwrap_err();
        assert!(err.contains("session_id") && err.contains("sent as text") && !err.contains("required"), "{err}");
    }

    #[test]
    fn a_missing_required_field_names_the_field() {
        let err = ClientMessage::parse(r#"{"type":"session.attach"}"#).unwrap_err();
        assert!(err.contains("session_id"), "{err}");
    }

    #[test]
    fn an_unknown_message_type_is_an_error_not_a_silent_ignore() {
        let err =
            ClientMessage::parse(r#"{"type":"session.nuke","session_id":"s_1"}"#).unwrap_err();
        assert!(err.contains("session.nuke"), "{err}");
    }

    #[test]
    fn hex_carries_bytes_a_json_string_could_not() {
        let bytes: Vec<u8> = (0..=255u8).collect();
        assert_eq!(from_hex(&to_hex(&bytes)).unwrap(), bytes);
        assert_eq!(to_hex(&[0x00, 0x1b, 0xff]), "001bff");
        assert!(from_hex("abc").unwrap_err().contains("odd length"));
        assert!(from_hex("zz").unwrap_err().contains("not a hex byte"));
    }

    #[test]
    fn an_attach_with_no_view_is_an_interactive_client() {
        let line = r#"{"type":"session.attach","session_id":"s_1"}"#;
        let ClientMessage::SessionAttach {
            view, cols, rows, ..
        } = ClientMessage::parse(line).unwrap()
        else {
            panic!("wrong variant");
        };
        assert_eq!(view, View::Rendered);
        assert_eq!((cols, rows), (80, 24));
    }

    #[test]
    fn a_zero_or_absurd_terminal_size_is_clamped_not_trusted() {
        let line = r#"{"type":"resize","session_id":"s_1","cols":0,"rows":99999}"#;
        let ClientMessage::Resize { cols, rows, .. } = ClientMessage::parse(line).unwrap() else {
            panic!("wrong variant");
        };
        assert_eq!(cols, 80, "a zero width was passed through");
        assert_eq!(rows, 1000);
    }

    #[test]
    fn a_decision_carries_no_name_for_the_client_to_fill_in() {
        let line = r#"{"type":"perm.decide","session_id":"s_1","call_id":"c1","answer":"y","operator":"somebody else"}"#;
        let decided = ClientMessage::parse(line).unwrap();
        let ClientMessage::PermDecide { session_id, .. } = &decided else {
            panic!("wrong variant");
        };
        assert_eq!(session_id, "s_1");
        assert!(
            !decided.to_json().to_string().contains("somebody else"),
            "a name the client sent survives into the decision, so the permission record \
             says whoever the caller claimed to be"
        );
    }

    #[test]
    fn a_message_that_names_a_session_says_a_page_must_be_watching_it() {
        let decided = ClientMessage::parse(
            r#"{"type":"perm.decide","session_id":"s_1","call_id":"c1","answer":"y"}"#,
        )
        .unwrap();
        assert_eq!(decided.reaches(), Reach::APageMustBeWatching("s_1"));
        assert_eq!(
            ClientMessage::List { all: false }.reaches(),
            Reach::NamesNoSession
        );
    }

    #[test]
    fn a_limit_or_a_switch_sent_in_the_wrong_shape_is_refused_rather_than_dropped() {
        let start = |extra: &str| {
            ClientMessage::parse(&format!(
                "{{\"type\":\"session.start\",\"project_path\":\"/p\",\"model\":\"m\"{extra}}}"
            ))
        };
        let ClientMessage::SessionStart { asked, .. } = start(",\"max_turns\":5,\"timeout_sec\":60").unwrap() else {
            panic!("not a start");
        };
        assert_eq!((asked.max_turns, asked.timeout_sec), (Some(5), Some(60)));
        let ClientMessage::SessionStart { asked, .. } = start("").unwrap() else { panic!("not a start") };
        assert_eq!((asked.max_turns, asked.timeout_sec), (None, None));
        let ClientMessage::SessionStart { asked, .. } = start(",\"max_turns\":0").unwrap() else { panic!("not a start") };
        assert_eq!(asked.max_turns, Some(0), "`--max-turns 0` (as many as it takes) no longer reaches the daemon");
        for extra in [",\"max_turns\":\"5\"", ",\"max_turns\":5000000000", ",\"max_turns\":-1", ",\"max_turns\":2.5", ",\"timeout_sec\":\"60\""] {
            let refused = start(extra).expect_err(&format!("{extra} started a session with no limit"));
            assert!(refused.contains("whole number"), "{refused}");
        }
        let refused = ClientMessage::parse("{\"type\":\"mode.set\",\"session_id\":\"s\",\"mode\":\"x\",\"activate\":\"false\"}")
            .expect_err("a switch sent as the string \"false\" turned the mode on");
        assert!(refused.contains("true or false"), "{refused}");
    }
}

#[cfg(test)]
mod session_notice_wire {
    use super::*;

    #[test]
    fn a_session_notice_keeps_its_scope_and_a_global_notice_stays_global() {
        let wire = ServerMessage::SessionNotice { session_id: "s_watch".into(), message: "Turn stopped.".into() }.to_json();
        assert_eq!(wire["session_id"], "s_watch");
        assert_eq!(wire["type"], "notice");
        let parsed = ServerMessage::parse(&wire.to_string()).unwrap();
        assert!(matches!(parsed, ServerMessage::SessionNotice { session_id, message } if session_id == "s_watch" && message == "Turn stopped."));
        let global = ServerMessage::Notice { message: "Update ready.".into() }.to_json();
        assert!(global.get("session_id").is_none());
        assert!(matches!(ServerMessage::parse(&global.to_string()).unwrap(), ServerMessage::Notice { .. }));
    }
}

#[cfg(test)]
mod chronicle_gap_request_tests {
    #[test]
    fn chronicle_gap_reports_require_an_explicit_true_flag() {
        for flag in [None, Some(false), Some(true)] {
            let mut raw = serde_json::json!({"type":"chronicle.steps","session_id":"s_one"});
            if let Some(flag) = flag { raw["gaps"] = serde_json::json!(flag); }
            let parsed = super::ClientMessage::parse(&raw.to_string()).unwrap();
            let encoded = parsed.to_json();
            assert_eq!(encoded["gaps"], serde_json::json!(flag == Some(true)));
            assert!(matches!(super::ClientMessage::parse(&encoded.to_string()).unwrap(), super::ClientMessage::ChronicleSteps { gaps, .. } if gaps == (flag == Some(true))));
        }
    }
}

#[cfg(test)]
mod terminal_report_tests {
    use super::*;

    #[test]
    fn terminal_metadata_is_boolean_and_scoped_to_attachment() {
        for terminal in [false, true] {
            let line = json!({"type":"session.attach","session_id":"s_terminal","terminal":terminal}).to_string();
            assert_eq!(reported_terminal(&line).unwrap(), Some(terminal));
            assert!(!fields_not_read(&line).iter().any(|key| key == "terminal"));
        }
        assert_eq!(reported_terminal(r#"{"type":"session.attach","session_id":"s_terminal"}"#).unwrap(), Some(false));
        assert_eq!(reported_terminal(r#"{"type":"status","session_id":"s_terminal","terminal":true}"#).unwrap(), None);
        for terminal in [json!("true"), json!(1), Value::Null] {
            let line = json!({"type":"session.attach","session_id":"s_terminal","terminal":terminal}).to_string();
            let refusal = reported_terminal(&line).unwrap_err();
            assert!(refusal.contains("client") && refusal.contains("retry"));
        }
    }
}

#[cfg(test)]
mod list_save_tests {
    #[test]
    fn a_list_save_round_trips_strings_and_rejects_non_strings_by_value() {
        let wire = serde_json::json!({"type":"setting.set_list", "key":"platforms.allowed_chat_ids", "values":["room", "-42"]});
        let parsed = super::ClientMessage::parse(&wire.to_string()).unwrap();
        assert_eq!(parsed.to_json(), wire);
        for values in [None, Some(serde_json::json!("room"))] {
            let mut wire = serde_json::json!({"type":"setting.set_list", "key":"platforms.allowed_chat_ids"});
            if let Some(values) = values { wire["values"] = values; }
            let why = super::ClientMessage::parse(&wire.to_string()).err().unwrap();
            assert!(why.contains("operator") && why.contains("array of strings") && why.contains("Nothing was saved"), "{why}");
        }
        for bad in [serde_json::json!(42), serde_json::json!(false), serde_json::json!(null)] {
            let wire = serde_json::json!({"type":"setting.set_list", "key":"platforms.allowed_chat_ids", "values":["room", bad]});
            let why = super::ClientMessage::parse(&wire.to_string()).err().unwrap();
            assert!(why.contains(&bad.to_string()), "{why}");
        }
    }
}
