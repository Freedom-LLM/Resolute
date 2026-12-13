use crate::events::ActionClass;

pub const PROGRESS_EVENT: &str = "mcp_progress";
pub const LOG_EVENT: &str = "mcp_log";
pub const RESOURCE_UPDATED_EVENT: &str = "mcp_resource_updated";

pub const PROGRESS_NOTIFICATION: &str = "notifications/progress";
pub const LOG_NOTIFICATION: &str = "notifications/message";

pub const MAX_LOG_MESSAGE_BYTES: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogMessage {
    pub level: String,
    pub logger: Option<String>,
    pub message: String,
    pub truncated: bool,
}

pub fn parse_log(redactor: &crate::sandbox::redaction::Redactor, params: &serde_json::Value) -> LogMessage {
    let level = params
        .get("level")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("info")
        .to_string();
    let logger = params
        .get("logger")
        .and_then(serde_json::Value::as_str)
        .filter(|name| !name.is_empty())
        .map(str::to_string);
    let raw = match params.get("data") {
        Some(serde_json::Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
        None => String::new(),
    };
    let clean = redactor.redact(&raw).0;
    let (message, truncated) = truncate_log(&clean);
    LogMessage {
        level,
        logger,
        message,
        truncated,
    }
}

fn truncate_log(raw: &str) -> (String, bool) {
    if raw.len() <= MAX_LOG_MESSAGE_BYTES {
        return (raw.to_string(), false);
    }
    let mut end = MAX_LOG_MESSAGE_BYTES;
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    (raw[..end].to_string(), true)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    pub token: String,
    pub progress: f64,
    pub total: Option<f64>,
    pub message: Option<String>,
}

pub fn parse_progress(params: &serde_json::Value) -> Progress {
    let token = match params.get("progressToken") {
        Some(serde_json::Value::String(text)) => text.clone(),
        Some(serde_json::Value::Number(number)) => number.to_string(),
        _ => String::new(),
    };
    Progress {
        token,
        progress: params
            .get("progress")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or_default(),
        total: params.get("total").and_then(serde_json::Value::as_f64),
        message: params
            .get("message")
            .and_then(serde_json::Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_string),
    }
}

pub fn progress_line(server: &str, progress: &Progress) -> String {
    let position = match progress.total {
        Some(total) if total > 0.0 => format!(
            "{}/{} ({:.0}%)",
            trim_number(progress.progress),
            trim_number(total),
            (progress.progress / total) * 100.0
        ),
        _ => trim_number(progress.progress),
    };
    match &progress.message {
        Some(message) => format!("MCP server `{server}`: {position} - {message}"),
        None => format!("MCP server `{server}`: {position}"),
    }
}

pub fn log_line(server: &str, log: &LogMessage) -> String {
    match &log.logger {
        Some(logger) => format!(
            "MCP server `{server}` [{}] {logger}: {}",
            log.level, log.message
        ),
        None => format!("MCP server `{server}` [{}] {}", log.level, log.message),
    }
}

fn trim_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{value:.0}")
    } else {
        format!("{value}")
    }
}

pub const RECONNECT_BACKOFF_SECS: &[u64] = &[1, 2, 4];

pub const DEFAULT_AUTO_BACKGROUND_SECS: u64 = 120;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Annotations {
    pub read_only_hint: bool,
    pub destructive_hint: bool,
    pub idempotent_hint: bool,
    pub open_world_hint: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotationVerdict {
    Class(ActionClass),
    RunPipeline,
}

pub fn classify(annotations: Annotations) -> AnnotationVerdict {
    if annotations.destructive_hint {
        return AnnotationVerdict::Class(ActionClass::Write);
    }
    if annotations.read_only_hint {
        return AnnotationVerdict::Class(ActionClass::Evidence);
    }
    AnnotationVerdict::RunPipeline
}

pub fn safe_to_rerun(annotations: Annotations) -> bool {
    annotations.idempotent_hint
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerTrust {
    Full,
    Trusted,
    ReadOnly,
    AskEach,
}

impl ServerTrust {
    pub fn as_str(self) -> &'static str {
        match self {
            ServerTrust::Full => "full",
            ServerTrust::Trusted => "trusted",
            ServerTrust::ReadOnly => "read-only",
            ServerTrust::AskEach => "ask-each",
        }
    }

    pub fn parse(raw: &str) -> Option<ServerTrust> {
        Some(match raw {
            "full" => ServerTrust::Full,
            "trusted" => ServerTrust::Trusted,
            "read-only" => ServerTrust::ReadOnly,
            "ask-each" => ServerTrust::AskEach,
            _ => return None,
        })
    }

    pub fn permits(self, class: ActionClass) -> bool {
        match self {
            ServerTrust::ReadOnly => class.is_read_class(),
            _ => true,
        }
    }

    pub fn prompts(self, class: ActionClass, granted_before: bool) -> bool {
        match self {
            ServerTrust::Trusted => false,
            ServerTrust::AskEach => true,
            ServerTrust::Full => !granted_before && class.prompts_by_default(),
            ServerTrust::ReadOnly => class.prompts_by_default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Global,
    PerSession,
}

impl Scope {
    pub fn survives_session_end(self) -> bool {
        self == Scope::Global
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContentBlock {
    Text {
        bytes: usize,
    },
    Image {
        description: String,
        bytes: usize,
    },
    ResourceRef {
        uri: String,
    },
    Audio {
        path: String,
        media_type: String,
        bytes: usize,
    },
}

impl ContentBlock {
    pub fn type_name(&self) -> &'static str {
        match self {
            ContentBlock::Text { .. } => "text",
            ContentBlock::Image { .. } => "image",
            ContentBlock::ResourceRef { .. } => "resource",
            ContentBlock::Audio { .. } => "audio",
        }
    }

    pub fn fallback_text(&self) -> Option<String> {
        match self {
            ContentBlock::Image { description, .. } => Some(format!("[image: {description}]")),
            _ => None,
        }
    }

    pub fn substitute(&self) -> Option<String> {
        match self {
            ContentBlock::Text { .. } => None,
            ContentBlock::Image { .. } => self.fallback_text(),
            ContentBlock::Audio {
                path,
                media_type,
                bytes,
            } => Some(format!(
                "[audio: {path} - {media_type}, {}]",
                crate::context::stubs::human_bytes(*bytes)
            )),
            ContentBlock::ResourceRef { uri } => Some(format!("[resource ref: {uri}]")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthState {
    Ok,
    NeedsAuth,
}

pub fn on_unauthorized(already_retried: bool) -> AuthState {
    if already_retried {
        AuthState::NeedsAuth
    } else {
        AuthState::Ok
    }
}

pub const CREDENTIALS_NEVER_LOGGED: &str = "Auth material is held by the daemon and never written to the event log. A replayed session \
     shows that a call authenticated, not what it authenticated with.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_destructive_hint_settles_as_write() {
        assert_eq!(
            classify(Annotations {
                destructive_hint: true,
                ..Annotations::default()
            }),
            AnnotationVerdict::Class(ActionClass::Write)
        );
    }

    #[test]
    fn a_read_only_hint_settles_as_evidence() {
        assert_eq!(
            classify(Annotations {
                read_only_hint: true,
                ..Annotations::default()
            }),
            AnnotationVerdict::Class(ActionClass::Evidence)
        );
    }

    #[test]
    fn a_server_declaring_both_hints_is_taken_as_destructive() {
        assert_eq!(
            classify(Annotations {
                read_only_hint: true,
                destructive_hint: true,
                ..Annotations::default()
            }),
            AnnotationVerdict::Class(ActionClass::Write)
        );
    }

    #[test]
    fn no_annotations_falls_through_to_the_pipeline() {
        assert_eq!(
            classify(Annotations::default()),
            AnnotationVerdict::RunPipeline
        );
    }

    #[test]
    fn an_idempotent_hint_only_informs_the_staleness_guard() {
        let annotations = Annotations {
            idempotent_hint: true,
            ..Annotations::default()
        };
        assert!(safe_to_rerun(annotations));
        assert_eq!(classify(annotations), AnnotationVerdict::RunPipeline);
    }

    #[test]
    fn the_four_trust_levels_round_trip() {
        for trust in [
            ServerTrust::Full,
            ServerTrust::Trusted,
            ServerTrust::ReadOnly,
            ServerTrust::AskEach,
        ] {
            assert_eq!(ServerTrust::parse(trust.as_str()), Some(trust));
        }
        assert_eq!(ServerTrust::parse("mostly-fine"), None);
    }

    #[test]
    fn read_only_refuses_a_write_class_tool_outright() {
        assert!(!ServerTrust::ReadOnly.permits(ActionClass::Write));
        assert!(ServerTrust::ReadOnly.permits(ActionClass::Evidence));
        assert!(ServerTrust::ReadOnly.permits(ActionClass::Verification));
        for trust in [
            ServerTrust::Full,
            ServerTrust::Trusted,
            ServerTrust::AskEach,
        ] {
            assert!(trust.permits(ActionClass::Write), "{trust:?}");
        }
    }

    #[test]
    fn ask_each_prompts_even_for_a_read() {
        assert!(ServerTrust::AskEach.prompts(ActionClass::Evidence, true));
    }

    #[test]
    fn trusted_never_prompts() {
        assert!(!ServerTrust::Trusted.prompts(ActionClass::Write, false));
    }

    #[test]
    fn full_asks_on_first_use_and_not_again() {
        assert!(ServerTrust::Full.prompts(ActionClass::Write, false));
        assert!(!ServerTrust::Full.prompts(ActionClass::Write, true));
    }

    #[test]
    fn a_global_server_outlives_a_session_and_a_project_one_does_not() {
        assert!(Scope::Global.survives_session_end());
        assert!(!Scope::PerSession.survives_session_end());
    }

    #[test]
    fn a_non_vision_model_sees_a_description_instead_of_an_image() {
        let block = ContentBlock::Image {
            description: "a bar chart of build times".into(),
            bytes: 40_000,
        };
        assert_eq!(
            block.fallback_text().as_deref(),
            Some("[image: a bar chart of build times]")
        );
        assert_eq!(block.type_name(), "image");
    }

    #[test]
    fn only_images_have_a_text_fallback() {
        assert_eq!(ContentBlock::Text { bytes: 10 }.fallback_text(), None);
        assert_eq!(
            ContentBlock::Audio {
                path: "a.wav".into(),
                media_type: "audio/wav".into(),
                bytes: 10
            }
            .fallback_text(),
            None
        );
    }

    #[test]
    fn every_block_type_is_nameable_for_the_log() {
        for block in [
            ContentBlock::Text { bytes: 1 },
            ContentBlock::Image {
                description: "x".into(),
                bytes: 1,
            },
            ContentBlock::ResourceRef { uri: "x".into() },
            ContentBlock::Audio {
                path: "x".into(),
                media_type: "audio/wav".into(),
                bytes: 1,
            },
        ] {
            assert!(!block.type_name().is_empty());
        }
    }

    #[test]
    fn a_first_401_refreshes_and_a_second_needs_the_operator() {
        assert_eq!(on_unauthorized(false), AuthState::Ok);
        assert_eq!(on_unauthorized(true), AuthState::NeedsAuth);
    }

    #[test]
    fn credentials_never_reach_the_event_log() {
        assert!(CREDENTIALS_NEVER_LOGGED.contains("never written to the event log"));
        use crate::events::{Event, log::EventLog};
        use crate::storage::{Layout, perms::Policy};
        use serde_json::json;
        let root = crate::storage::scratch::root().join(format!("mcp-credential-log-{}-{:?}", std::process::id(), std::thread::current().id()));
        let layout = Layout::at(&root);
        let secret = "amber-orchard-kestrel-4821";
        let redactor = crate::sandbox::redaction::Redactor::new().with_known("mcp.connection_key", secret);
        let mut log = EventLog::open(&layout, "s_credential", Policy::default(), 4096).unwrap();
        log.set_redactor(redactor.clone());
        let message = |text: &str| {
            let parsed = parse_log(&redactor, &json!({"level": "info", "data": text}));
            Event::new(0, crate::events::clock::now_iso8601(), "s_credential", LOG_EVENT,
                json!({"server": "remote", "level": parsed.level, "message": parsed.message}).as_object().unwrap().clone())
        };
        log.append(message("server available")).unwrap();
        let written = log.append(message(&format!("authenticated using {secret}")));
        let body = std::fs::read_to_string(log.path()).unwrap();
        drop(log);
        std::fs::remove_dir_all(root).unwrap();
        assert!(written.is_ok(), "a redacted MCP log must be retained: {written:?}");
        assert!(body.contains("server available"), "the normal control was not recorded");
        assert!(body.contains(LOG_EVENT), "the MCP event was not written");
        assert!(!body.contains(secret), "an MCP credential reached the stored log");
        assert!(body.contains("[REDACTED:"), "the stored record does not say the credential was withheld");
    }

    #[test]
    fn the_reconnect_backoff_is_one_two_four() {
        assert_eq!(RECONNECT_BACKOFF_SECS, &[1, 2, 4]);
        assert_eq!(RECONNECT_BACKOFF_SECS.len(), 3, "max 3 retries");
    }

    #[test]
    fn the_budgets_and_timeouts_are_the_declared_numbers() {
        assert_eq!(super::super::limits::DEFAULT_SAMPLING_PER_TURN, 5);
        assert_eq!(super::super::limits::DEFAULT_SUBSCRIPTIONS_PER_SERVER, 50);
        assert_eq!(super::super::elicitation::DEFAULT_TIMEOUT_SECS, 300);
        assert_eq!(DEFAULT_AUTO_BACKGROUND_SECS, 120);
    }

    #[test]
    fn a_progress_token_is_carried_as_text_whichever_way_it_arrived() {
        let from_string = parse_progress(&serde_json::json!({"progressToken": "job-7"}));
        let from_number = parse_progress(&serde_json::json!({"progressToken": 7}));
        assert_eq!(from_string.token, "job-7");
        assert_eq!(from_number.token, "7");
    }

    #[test]
    fn a_fractional_progress_survives() {
        let progress = parse_progress(&serde_json::json!({"progress": 0.5, "total": 1}));
        assert_eq!(progress.progress, 0.5);
        assert_eq!(progress.total, Some(1.0));
    }

    #[test]
    fn a_percentage_is_shown_only_when_the_server_declared_a_total() {
        let with_total = Progress {
            token: "t".into(),
            progress: 40.0,
            total: Some(100.0),
            message: Some("walking the corpus".into()),
        };
        let line = progress_line("indexer", &with_total);
        assert!(line.contains("40/100 (40%)"), "{line}");
        assert!(line.contains("walking the corpus"), "{line}");
        assert!(line.contains("indexer"), "the server is not named: {line}");

        let open_ended = Progress {
            token: "t".into(),
            progress: 40.0,
            total: None,
            message: None,
        };
        let line = progress_line("indexer", &open_ended);
        assert!(line.contains("40"), "{line}");
        assert!(!line.contains('%'), "a percentage was invented: {line}");
        assert!(!line.contains("40.0"), "{line}");
    }

    #[test]
    fn a_log_message_carries_the_servers_own_level_and_a_structured_body() {
        let plain = parse_log(&crate::sandbox::redaction::Redactor::new(), &serde_json::json!({
            "level": "warning", "logger": "walk", "data": "skipped 3 files"
        }));
        assert_eq!(plain.level, "warning");
        assert_eq!(plain.logger.as_deref(), Some("walk"));
        assert_eq!(plain.message, "skipped 3 files");
        assert!(!plain.truncated);

        let structured = parse_log(&crate::sandbox::redaction::Redactor::new(), &serde_json::json!({"data": {"files": 3}}));
        assert!(structured.message.contains("\"files\""), "{structured:?}");
        assert_eq!(structured.level, "info");
        assert_eq!(structured.logger, None);
    }

    #[test]
    fn an_oversized_log_line_is_cut_and_says_so() {
        let huge = "x".repeat(MAX_LOG_MESSAGE_BYTES * 2);
        let log = parse_log(&crate::sandbox::redaction::Redactor::new(), &serde_json::json!({"data": huge}));
        assert!(log.truncated);
        assert_eq!(log.message.len(), MAX_LOG_MESSAGE_BYTES);

        let fits = "y".repeat(MAX_LOG_MESSAGE_BYTES);
        let log = parse_log(&crate::sandbox::redaction::Redactor::new(), &serde_json::json!({"data": fits}));
        assert!(!log.truncated);
        assert_eq!(log.message.len(), MAX_LOG_MESSAGE_BYTES);
    }

    #[test]
    fn a_cut_lands_on_a_character_boundary() {
        let mut raw = "a".repeat(MAX_LOG_MESSAGE_BYTES - 1);
        raw.push('é');
        raw.push_str("tail");
        let log = parse_log(&crate::sandbox::redaction::Redactor::new(), &serde_json::json!({"data": raw}));
        assert!(log.truncated);
        assert_eq!(log.message.len(), MAX_LOG_MESSAGE_BYTES - 1);
        assert!(!log.message.ends_with('é'), "the character was split");
    }

    #[test]
    fn a_log_line_on_the_screen_names_the_server_and_the_level() {
        let with_logger = LogMessage {
            level: "error".into(),
            logger: Some("indexer.walk".into()),
            message: "boom".into(),
            truncated: false,
        };
        let line = log_line("indexer", &with_logger);
        assert!(line.contains("indexer.walk"), "{line}");
        assert!(line.contains("[error]"), "{line}");
        assert!(line.contains("boom"), "{line}");

        let without = LogMessage {
            logger: None,
            ..with_logger
        };
        let line = log_line("indexer", &without);
        assert!(line.contains("[error] boom"), "{line}");
    }
}
