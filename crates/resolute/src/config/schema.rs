#[derive(Clone, Copy, Debug)]
pub enum DefaultVal {
    Str(&'static str),
    Int(i64),
    Bool(bool),
    StrList(&'static [&'static str]),
    IntList(&'static [u64]),
}

impl DefaultVal {
    pub fn written_as(self) -> String {
        match self {
            DefaultVal::Str(text) => format!("\"{text}\""),
            DefaultVal::Int(number) => number.to_string(),
            DefaultVal::Bool(state) => state.to_string(),
            DefaultVal::StrList(items) => format!(
                "[{}]",
                items
                    .iter()
                    .map(|item| format!("\"{item}\""))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            DefaultVal::IntList(items) => format!(
                "[{}]",
                items
                    .iter()
                    .map(u64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }
}

#[allow(dead_code)]
#[derive(Debug)]
pub enum Ty {
    Str,
    Bool,
    Float,
    Int {
        min: Option<i64>,
        max: Option<i64>,
        unlimited_zero: bool,
        held_count: bool,
    },
    StrArray,
    IntArray,
    Enum(&'static [&'static str]),
    Table(&'static [Field]),
    MapOf(&'static Ty),
    Free,
}

#[derive(Debug)]
pub struct Field {
    pub key: &'static str,
    pub ty: Ty,
    pub default: Option<DefaultVal>,
}

const fn field(key: &'static str, ty: Ty) -> Field {
    Field {
        key,
        ty,
        default: None,
    }
}

const fn field_default(key: &'static str, ty: Ty, default: DefaultVal) -> Field {
    Field {
        key,
        ty,
        default: Some(default),
    }
}

const fn int_min(min: i64) -> Ty {
    Ty::Int {
        unlimited_zero: false, held_count: false,
        min: Some(min),
        max: None,
    }
}

const LONGEST_WAIT_SECS: i64 = u32::MAX as i64;

const fn int_range(min: i64, max: i64) -> Ty {
    Ty::Int {
        unlimited_zero: false, held_count: false,
        min: Some(min),
        max: Some(max),
    }
}

const fn held_count_range(min: i64, max: i64) -> Ty {
    Ty::Int { min: Some(min), max: Some(max), unlimited_zero: false, held_count: true }
}

const MAX_CONTEXT_INDEX_COUNT: i64 = if usize::BITS >= 64 { i64::MAX } else { usize::MAX as i64 };

static CONTEXT_MANAGEMENT: &[Field] = &[
    field_default("enabled", Ty::Bool, DefaultVal::Bool(true)),
    field_default("force_prune_turns", held_count_range(1, u32::MAX as i64), DefaultVal::Int(5)),
    field_default("pin_threshold", held_count_range(1, u32::MAX as i64), DefaultVal::Int(2)),
    field_default("pin_share", held_count_range(0, 100), DefaultVal::Int(25)),
    field("pin_budget", held_count_range(0, MAX_CONTEXT_INDEX_COUNT)),
    field_default("retrieval_budget", held_count_range(0, u32::MAX as i64), DefaultVal::Int(10)),
    field_default(
        "tool_output_trim_chars",
        int_min(1),
        DefaultVal::Int(crate::context::prune::DEFAULT_INGESTION_STUB_BYTES as i64),
    ),
    field_default(
        "file_cabinet_notify_bytes",
        int_min(0),
        DefaultVal::Int(5 * 1024 * 1024 * 1024),
    ),
];

static TOOL_BUDGET_VALUE: Ty = held_count_range(0, u32::MAX as i64);

static SECRETS_VALUE: Ty = Ty::Str;

static PLUGIN_RESTART: &[Field] = &[
    field_default(
        "backoff_seconds",
        Ty::IntArray,
        DefaultVal::IntList(crate::plugin::supervisor::DEFAULT_BACKOFF_SECONDS),
    ),
    field_default(
        "max_retries",
        int_min(0),
        DefaultVal::Int(crate::plugin::supervisor::DEFAULT_MAX_RETRIES as i64),
    ),
];

static MCP_SERVERS_VALUE: Ty = Ty::Free;

static MCP: &[Field] = &[
    field("servers", Ty::MapOf(&MCP_SERVERS_VALUE)),
    field_default(
        "subscriptions_per_server",
        int_min(0),
        DefaultVal::Int(crate::mcp::limits::DEFAULT_SUBSCRIPTIONS_PER_SERVER as i64),
    ),
    field_default(
        "subscriptions_global",
        int_min(0),
        DefaultVal::Int(crate::mcp::limits::DEFAULT_SUBSCRIPTIONS_GLOBAL as i64),
    ),
    field_default(
        "sampling_per_turn",
        int_min(0),
        DefaultVal::Int(crate::mcp::limits::DEFAULT_SAMPLING_PER_TURN as i64),
    ),
    field_default(
        "sampling_per_session",
        int_min(0),
        DefaultVal::Int(crate::mcp::limits::DEFAULT_SAMPLING_PER_SESSION as i64),
    ),
    field_default(
        "health_check_interval",
        int_range(0, 86_400),
        DefaultVal::Int(crate::mcp::limits::DEFAULT_HEALTH_INTERVAL_SECS as i64),
    ),
    field_default(
        "long_call_threshold",
        int_range(1, 86_400),
        DefaultVal::Int(crate::mcp::client::DEFAULT_AUTO_BACKGROUND_SECS as i64),
    ),
];

static MCP_SERVER: &[Field] = &[
    field("certificate_file", Ty::Str),
    field("identity_file", Ty::Str),
    field_default("allow_plain", Ty::Bool, DefaultVal::Bool(false)),
    field_default("network_enabled", Ty::Bool, DefaultVal::Bool(false)),
    field_default("slots", int_range(32, 64), DefaultVal::Int(32)),
    field("trusted_interfaces", Ty::StrArray),
    field("trusted_ranges", Ty::StrArray),
    field_default("enabled", Ty::Bool, DefaultVal::Bool(false)),
    field_default(
        "transports",
        Ty::StrArray,
        DefaultVal::StrList(crate::mcp::provider::DEFAULT_TRANSPORTS),
    ),
    field("unix_socket", Ty::Str),
    field_default("sse_port", int_range(1, 65535), DefaultVal::Int(17777)),
    field_default(
        "websocket_port",
        int_range(1, 65535),
        DefaultVal::Int(17778),
    ),
    field("allowed_origins", Ty::StrArray),
    field_default(
        "rate_limit_per_client",
        int_range(1, 100_000),
        DefaultVal::Int(crate::mcp::streaming::DEFAULT_RATE_LIMIT_PER_CLIENT as i64),
    ),
    field_default(
        "rate_limit_global",
        int_range(1, 1_000_000),
        DefaultVal::Int(crate::mcp::streaming::DEFAULT_RATE_LIMIT_GLOBAL as i64),
    ),
    field_default(
        "ring_buffer",
        int_range(1, 1_000_000),
        DefaultVal::Int(crate::mcp::streaming::DEFAULT_RING_BUFFER as i64),
    ),
    field_default(
        "elicitation_trust_levels",
        Ty::StrArray,
        DefaultVal::StrList(crate::mcp::provider::DEFAULT_ELICITATION_TRUST),
    ),
    field("exposed_roots", Ty::StrArray),
    field_default(
        "elicitation_timeout_secs",
        int_range(1, 86_400),
        DefaultVal::Int(300),
    ),
    field("call_timeout_secs", int_range(1, 86_400)),
];

static HOOKS_BUILTIN_VALUE: Ty = Ty::Bool;
static HOOKS_CUSTOM_VALUE: Ty = Ty::Free;

static HOOKS: &[Field] = &[
    field("working_directory", Ty::Str),
    field("builtin", Ty::MapOf(&HOOKS_BUILTIN_VALUE)),
    field("custom", Ty::MapOf(&HOOKS_CUSTOM_VALUE)),
];

static SKILLS: &[Field] = &[field_default(
    "slot_budget",
    int_min(1),
    DefaultVal::Int(2000),
)];

static MEMORY: &[Field] = &[
    field_default("index_char_limit", int_min(1), DefaultVal::Int(8000)),
    field("topic_char_limit", int_min(1)),
];

static BASH_ALLOWLIST: &[Field] = &[field("commands", Ty::StrArray)];

static TOOLS: &[Field] = &[field_default(
    "environment",
    Ty::StrArray,
    DefaultVal::StrList(crate::sandbox::environment::DEFAULT_PASS_THROUGH),
)];

static AGENT_RUNTIME: &[Field] = &[
    field_default("multi_agent", Ty::Bool, DefaultVal::Bool(false)),
    field_default("max_message_queue", int_min(1), DefaultVal::Int(100)),
    field_default("message_expiry_days", int_min(1), DefaultVal::Int(7)),
    field("answers_messages", Ty::Str),
];

static LIMITS: &[Field] = &[
    field("question_timeout_minutes", int_range(1, LONGEST_WAIT_SECS / 60)),
    field_default(
        "grep_file_bytes",
        int_range(1, 1024 * 1024 * 1024),
        DefaultVal::Int(crate::tools::exec::GREP_FILE_CAP_BYTES as i64),
    ),
    field_default(
        "hook_inject_chars",
        int_min(1),
        DefaultVal::Int(crate::hooks::runner::HOOK_INJECT_CHARS as i64),
    ),
    field_default("container_memory_mb", int_min(1), DefaultVal::Int(512)),
    field_default("container_run_as_root", Ty::Bool, DefaultVal::Bool(false)),
    field_default("container_cap_add", Ty::StrArray, DefaultVal::StrList(&[])),
    field_default("container_disk_mb", int_min(1), DefaultVal::Int(256)),
    field_default("session_disk_mb", int_min(0), DefaultVal::Int(0)),
    field_default("free_disk_reserve_inodes", int_min(1), DefaultVal::Int(100000)),
    field_default("free_disk_reserve_mb", int_min(1), DefaultVal::Int(1024)),
    field_default("container_cpus", int_min(1), DefaultVal::Int(1)),
    field_default("container_pids_limit", int_min(1), DefaultVal::Int(100)),
    field("container_build_timeout_secs", int_range(1, LONGEST_WAIT_SECS)),
    field("container_action_timeout_secs", int_range(1, LONGEST_WAIT_SECS)),
    field_default(
        "hook_timeout_secs",
        int_range(1, LONGEST_WAIT_SECS),
        DefaultVal::Int(crate::hooks::runner::HOOK_TIMEOUT.as_secs() as i64),
    ),
    field("migration_timeout_secs", int_range(1, LONGEST_WAIT_SECS)),
    field("tool_wall_time_max_secs", int_range(1, LONGEST_WAIT_SECS)),
    field_default(
        "retrieve_span_lines",
        int_min(1),
        DefaultVal::Int(crate::tools::retrieve::DEFAULT_SPAN_LINES as i64),
    ),
    field_default(
        "retrieve_max_matches",
        int_min(1),
        DefaultVal::Int(crate::tools::retrieve::MAX_MATCHES as i64),
    ),
];

static REPORTING: &[Field] = &[field_default("enabled", Ty::Bool, DefaultVal::Bool(true))];

static NETWORK: &[Field] = &[field_default("egress_allowlist", Ty::StrArray, DefaultVal::StrList(&[]))];

static PLUGIN_CONFINEMENT_VALUE: Ty = Ty::Enum(&["confined", "unconfined"]);

static PLUGINS: &[Field] = &[
    field("confinement", Ty::MapOf(&PLUGIN_CONFINEMENT_VALUE)),
    field("enabled", Ty::MapOf(&PLUGIN_ENABLED_VALUE)),
    field("sources", Ty::StrArray),
];

static PLUGIN_ENABLED_VALUE: Ty = Ty::Bool;

static REBEL_OVERRIDE_VALUE: Ty = Ty::Enum(&["blocked", "confirm", "allow"]);

static REBEL: &[Field] = &[field("overrides", Ty::MapOf(&REBEL_OVERRIDE_VALUE))];

static SCAN: &[Field] = &[field("analyzers", Ty::StrArray)];

static WEB_SEARCH: &[Field] = &[
    field_default(
        "provider",
        Ty::Enum(&[
            "none",
            "off",
            "tavily",
            "exa",
            "parallel",
            "firecrawl",
            "brave",
            "searxng",
        ]),
        DefaultVal::Str("none"),
    ),
    field("base_url", Ty::Str),
    field("api_key", Ty::Str),
];

static DASHBOARD: &[Field] = &[
    field_default("enabled", Ty::Bool, DefaultVal::Bool(true)),
    field_default("bind", Ty::Str, DefaultVal::Str("127.0.0.1")),
    field("served_as", Ty::Str),
    field_default("behind_a_proxy", Ty::Bool, DefaultVal::Bool(false)),
    field_default("tls", Ty::Enum(crate::daemon::dashboard_tls::MODES), DefaultVal::Str("auto")),
    field_default("plain_http_on_the_network", Ty::Bool, DefaultVal::Bool(false)),
    field(
        "port",
        Ty::Int {
            min: Some(0),
            max: Some(65535),
            unlimited_zero: false, held_count: false,
        },
    ),
];

static WEB: &[Field] = &[
    field(
        "timeout_secs",
        Ty::Int {
            min: Some(1),
            max: Some(300),
            unlimited_zero: false, held_count: false,
        },
    ),
    field_default(
        "max_content_bytes",
        int_range(1024, 256 * 1024 * 1024),
        DefaultVal::Int(5_242_880),
    ),
    field("user_agent", Ty::Str),
    field("search", Ty::Table(WEB_SEARCH)),
];

static DISPLAY: &[Field] = &[
    field_default("line_numbers", Ty::Bool, DefaultVal::Bool(false)),
    field_default("code_theme", Ty::Str, DefaultVal::Str("base16-ocean.dark")),
    field_default("follow_the_latest", Ty::Bool, DefaultVal::Bool(true)),
    field("chat_font", Ty::Str),
    field("chat_size", Ty::Str),
    field("theme", Ty::Enum(THEMES)),
    field("color", Ty::Enum(COLORS)),
];

pub static THEMES: &[&str] = &["dark", "light"];

pub static COLORS: &[&str] = &["blue", "orange", "green", "red", "tan", "yellow"];

pub static UTC_OFFSETS: &[&str] = &[
    "UTC-12:00",
    "UTC-11:00",
    "UTC-10:00",
    "UTC-09:30",
    "UTC-09:00",
    "UTC-08:00",
    "UTC-07:00",
    "UTC-06:00",
    "UTC-05:00",
    "UTC-04:00",
    "UTC-03:30",
    "UTC-03:00",
    "UTC-02:00",
    "UTC-01:00",
    "UTC+00:00",
    "UTC+01:00",
    "UTC+02:00",
    "UTC+03:00",
    "UTC+03:30",
    "UTC+04:00",
    "UTC+04:30",
    "UTC+05:00",
    "UTC+05:30",
    "UTC+05:45",
    "UTC+06:00",
    "UTC+06:30",
    "UTC+07:00",
    "UTC+08:00",
    "UTC+08:45",
    "UTC+09:00",
    "UTC+09:30",
    "UTC+10:00",
    "UTC+10:30",
    "UTC+11:00",
    "UTC+12:00",
    "UTC+12:45",
    "UTC+13:00",
    "UTC+14:00",
];

static BACKUP: &[Field] = &[
    field_default("enabled", Ty::Bool, DefaultVal::Bool(false)),
    field_default("time", Ty::Str, DefaultVal::Str("03:00")),
    field_default("days", Ty::StrArray, DefaultVal::StrList(&[])),
    field_default("keep", Ty::Int { min: Some(1), max: None, unlimited_zero: false, held_count: false }, DefaultVal::Int(7)),
    field("folder", Ty::Str),
    field_default("max_size", Ty::Int { min: Some(0), max: None, unlimited_zero: true, held_count: false }, DefaultVal::Int(0)),
];

static UPDATE: &[Field] = &[field("mode", Ty::Enum(crate::daemon::updates::MODES))];

static OPERATOR: &[Field] = &[
    field("name", Ty::Str),
    field("agent_name", Ty::Str),
    field("email", Ty::Str),
    field("time_zone", Ty::Str),
    field_default(
        "utc_offset",
        Ty::Enum(UTC_OFFSETS),
        DefaultVal::Str("UTC+00:00"),
    ),
];

static PLATFORM_TELEGRAM: &[Field] = &[
    field("token", Ty::Str),
    field_default(
        "mode",
        Ty::Enum(&["long_polling", "webhook"]),
        DefaultVal::Str("long_polling"),
    ),
    field("webhook_url", Ty::Str),
    field("webhook_port", int_min(1)),
    field("webhook_secret", Ty::Str),
    field_default(
        "webhook_bind",
        Ty::Str,
        DefaultVal::Str(crate::daemon::webhook::DEFAULT_BIND),
    ),
    field("webhook_allowed_ips", Ty::StrArray),
    field("webhook_trusted_proxies", Ty::StrArray),
    field_default(
        "api_base_url",
        Ty::Str,
        DefaultVal::Str(crate::agents::telegram::DEFAULT_API_BASE),
    ),
];

static PLATFORM_DISCORD: &[Field] = &[
    field("token", Ty::Str),
    field_default(
        "api_base_url",
        Ty::Str,
        DefaultVal::Str(crate::agents::discord::DEFAULT_API_BASE),
    ),
    field_default(
        "gateway_url",
        Ty::Str,
        DefaultVal::Str(crate::agents::discord::DEFAULT_GATEWAY_URL),
    ),
];

static PLATFORM_SLACK: &[Field] = &[
    field("token", Ty::Str),
    field("app_token", Ty::Str),
    field_default(
        "api_base_url",
        Ty::Str,
        DefaultVal::Str(crate::agents::slack::DEFAULT_API_BASE),
    ),
];

static GOVERNANCE: &[Field] = &[field_default(
    "wake_rate",
    int_min(0),
    DefaultVal::Int(crate::agents::admission::DEFAULT_WAKE_RATE as i64),
)];

static PLATFORMS: &[Field] = &[
    field_default(
        "allow_permission_prompts",
        Ty::Bool,
        DefaultVal::Bool(false),
    ),
    field_default(
        "session_resume_timeout_hours",
        int_min(1),
        DefaultVal::Int(72),
    ),
    field_default("group_chats_read_memory", Ty::Bool, DefaultVal::Bool(false)),
    field_default("owner_chat_approvals", Ty::Bool, DefaultVal::Bool(true)),
    field("chat_daily_cost_limit", Ty::Float),
    field("chat_monthly_cost_limit", Ty::Float),
    field("allowed_chat_ids", Ty::StrArray),
    field("allowed_user_ids", Ty::StrArray),
    field("telegram", Ty::Table(PLATFORM_TELEGRAM)),
    field("discord", Ty::Table(PLATFORM_DISCORD)),
    field("slack", Ty::Table(PLATFORM_SLACK)),
];

static PROVIDERS_VALUE: Ty = Ty::Free;

static MODEL: &[Field] = &[
    field("backend", Ty::Str),
    field("id", Ty::Str),
    field("license_class", Ty::Enum(&["own", "permissive-reviewed", "restricted", "proprietary"])),
    field("api_key", Ty::Str),
    field("base_url", Ty::Str),
    field("context_length", int_min(1)),
    field("temperature", Ty::Float),
    field("max_tokens", int_min(1)),
    field("top_p", Ty::Float),
    field(
        "reasoning_effort",
        Ty::Enum(crate::modes::package::REASONING_EFFORTS),
    ),
];

static LOG_LEVELS: &[&str] = &["trace", "debug", "info", "warn", "error"];

pub static REMINDER_DELIVERIES: &[&str] = &["dashboard", "discord", "telegram", "slack"];

static SCHEDULE: &[Field] = &[
    field_default("max_model_events", int_range(1, 100000), DefaultVal::Int(crate::storage::schedule::DEFAULT_MODEL_EVENTS as i64)),
    field_default(
        "reminder_delivery",
        Ty::Enum(REMINDER_DELIVERIES),
        DefaultVal::Str("dashboard"),
    ),
    field("reminder_destination", Ty::Str),
];

static DAEMON: &[Field] = &[
    field_default(
        "socket_path",
        Ty::Str,
        DefaultVal::Str(crate::storage::SOCKET_FILE),
    ),
    field_default("log_level", Ty::Enum(LOG_LEVELS), DefaultVal::Str("info")),
    field_default(
        "log_path",
        Ty::Str,
        DefaultVal::Str(crate::storage::DAEMON_LOG_FILE),
    ),
    field_default(
        "pid_path",
        Ty::Str,
        DefaultVal::Str(crate::storage::PID_FILE),
    ),
    field_default(
        "shutdown_grace_secs",
        Ty::Int {
            min: Some(0),
            max: Some(300),
            unlimited_zero: false, held_count: false,
        },
        DefaultVal::Int(30),
    ),
    field_default("max_concurrent_sessions", int_min(1), DefaultVal::Int(10)),
    field_default("max_concurrent_tool_executions", int_min(1), DefaultVal::Int(20)),
    field_default("session_memory_budget_mb", int_min(1), DefaultVal::Int(512)),
    field_default("total_memory_budget_mb", int_min(1), DefaultVal::Int(4096)),
    field_default("disk_free_floor_mb", int_min(0), DefaultVal::Int(2048)),
];

static DAEMON_LOG: &[Field] = &[
    field_default("max_size_mb", int_min(1), DefaultVal::Int(10)),
    field_default("retain_days", int_min(0), DefaultVal::Int(5)),
    field_default("compressed_retain_days", int_min(0), DefaultVal::Int(10)),
];

static REDACTION: &[Field] = &[field("allow", Ty::StrArray)];

static STORES: &[Field] = &[
    field("prompts", Ty::Str),
    field("notes", Ty::Str),
    field("automations", Ty::Str),
    field("schedule", Ty::Str),
    field("automation_results", Ty::Str),
    field("projects", Ty::Str),
];

pub fn constraint(ty: &Ty) -> String {
    match ty {
        Ty::Str => "string".to_string(),
        Ty::Bool => "true or false".to_string(),
        Ty::Float => "number".to_string(),
        Ty::Int {
            min,
            max,
            unlimited_zero,
            ..
        } => {
            let mut said = "whole number".to_string();
            match (min, max) {
                (Some(low), Some(high)) => said.push_str(&format!(" from {low} to {high}")),
                (Some(low), None) => said.push_str(&format!(", {low} or more")),
                (None, Some(high)) => said.push_str(&format!(", {high} or less")),
                (None, None) => {}
            }
            if *unlimited_zero {
                said.push_str("; 0 means no limit");
            }
            said
        }
        Ty::StrArray => "list of strings".to_string(),
        Ty::IntArray => format!(
            "list of one or more whole numbers from 0 to {}",
            crate::plugin::supervisor::MAX_BACKOFF_SECONDS
        ),
        Ty::Enum(choices) => format!("one of: {}", choices.join(", ")),
        Ty::Table(_) => "section".to_string(),
        Ty::MapOf(inner) => format!("named entries, each {}", constraint(inner)),
        Ty::Free => "any value".to_string(),
    }
}

pub const NO_DEFAULT: &str = "(no default)";

fn declared_value(default: Option<DefaultVal>) -> String {
    match default {
        Some(value) => value.written_as(),
        None => NO_DEFAULT.to_string(),
    }
}

fn listing_rows(fields: &'static [Field], prefix: &str, out: &mut Vec<(String, String)>) {
    for field in fields {
        let dotted = match prefix.is_empty() {
            true => field.key.to_string(),
            false => format!("{prefix}.{}", field.key),
        };
        match &field.ty {
            Ty::Table(inner) => listing_rows(inner, &dotted, out),
            Ty::MapOf(inner) => out.push((
                format!("{dotted}.<name> = {}", declared_value(field.default)),
                constraint(inner),
            )),
            ty => out.push((
                if prefix == "network" && field.key == "egress_allowlist" { format!("{dotted} = (absent: the public internet is open; [] closes every destination)") } else { format!("{dotted} = {}", declared_value(field.default)) },
                constraint(ty),
            )),
        }
    }
}

const LISTING_COLUMN: usize = 48;
const LISTING_WIDTH: usize = 98;

pub fn declared_listing() -> String {
    let mut rows = Vec::new();
    listing_rows(ROOT, "", &mut rows);
    let column = rows
        .iter()
        .map(|(left, _)| left.chars().count() + 2)
        .max()
        .unwrap_or(0)
        .min(LISTING_COLUMN);
    let mut out = String::new();
    for (left, right) in &rows {
        out.push_str(left);
        match column.checked_sub(left.chars().count()) {
            Some(gap) if gap > 0 => out.push_str(&" ".repeat(gap)),
            _ => {
                out.push('\n');
                out.push_str(&" ".repeat(column));
            }
        }
        let mut at = column;
        for (index, word) in right.split(' ').enumerate() {
            if index > 0 {
                if at + 1 + word.chars().count() > LISTING_WIDTH {
                    out.push('\n');
                    out.push_str(&" ".repeat(column));
                    at = column;
                } else {
                    out.push(' ');
                    at += 1;
                }
            }
            out.push_str(word);
            at += word.chars().count();
        }
        out.push('\n');
    }
    out
}

pub static ROOT: &[Field] = &[
    field_default("default_mode", Ty::Str, DefaultVal::Str("none")),
    field_default("plan_approval", Ty::Bool, DefaultVal::Bool(false)),
    field(
        "max_turns",
        Ty::Int {
            min: Some(1),
            max: None,
            unlimited_zero: true, held_count: false,
        },
    ),
    field_default(
        "event_payload_inline_threshold_bytes",
        int_min(0),
        DefaultVal::Int(4096),
    ),
    field_default("max_concurrent_children", int_min(1), DefaultVal::Int(5)),
    field("model_timeout_sec", int_range(1, LONGEST_WAIT_SECS)),
    field("model_max_retries", int_min(0)),
    field_default("sandbox", Ty::Bool, DefaultVal::Bool(true)),
    field("allowed_tools", Ty::StrArray),
    field("disallowed_tools", Ty::StrArray),
    field("secrets_file", Ty::Str),
    field_default("session_retention_days", int_min(1), DefaultVal::Int(7)),
    field("secrets", Ty::MapOf(&SECRETS_VALUE)),
    field("data_root", Ty::Str),
    field("context_management", Ty::Table(CONTEXT_MANAGEMENT)),
    field("tool_budgets", Ty::MapOf(&TOOL_BUDGET_VALUE)),
    field("bash_allowlist", Ty::Table(BASH_ALLOWLIST)),
    field("plugin_restart", Ty::Table(PLUGIN_RESTART)),
    field("memory", Ty::Table(MEMORY)),
    field("skills", Ty::Table(SKILLS)),
    field("agent_runtime", Ty::Table(AGENT_RUNTIME)),
    field("platforms", Ty::Table(PLATFORMS)),
    field("schedule", Ty::Table(SCHEDULE)),
    field("governance", Ty::Table(GOVERNANCE)),
    field("limits", Ty::Table(LIMITS)),
    field("reporting", Ty::Table(REPORTING)),
    field("network", Ty::Table(NETWORK)),
    field("mcp_relay", Ty::Free),
    field("plugins", Ty::Table(PLUGINS)),
    field("rebel", Ty::Table(REBEL)),
    field("web", Ty::Table(WEB)),
    field("dashboard", Ty::Table(DASHBOARD)),
    field("scan", Ty::Table(SCAN)),
    field("display", Ty::Table(DISPLAY)),
    field("operator", Ty::Table(OPERATOR)),
    field("update", Ty::Table(UPDATE)),
    field("backup", Ty::Table(BACKUP)),
    field_default("paste_collapse_threshold", int_min(0), DefaultVal::Int(5)),
    field_default(
        "paste_collapse_char_threshold",
        int_min(0),
        DefaultVal::Int(2000),
    ),
    field("max_tool_calls_per_turn", held_count_range(0, u32::MAX as i64 - 1)),
    field_default("unlimited_per_turn", Ty::Bool, DefaultVal::Bool(false)),
    field("mcp", Ty::Table(MCP)),
    field("mcp_server", Ty::Table(MCP_SERVER)),
    field("hooks", Ty::Table(HOOKS)),
    field("model", Ty::Table(MODEL)),
    field("starting_model", Ty::Str),
    field("providers", Ty::MapOf(&PROVIDERS_VALUE)),
    field("daemon", Ty::Table(DAEMON)),
    field("daemon_log", Ty::Table(DAEMON_LOG)),
    field_default("file_permissions", Ty::Str, DefaultVal::Str("0600")),
    field("grants", Ty::Free),
    field("redaction", Ty::Table(REDACTION)),
    field("stores", Ty::Table(STORES)),
    field("tools", Ty::Table(TOOLS)),
];

#[derive(Debug)]
pub struct ProjectRule {
    pub key: &'static str,
    pub refusal: Option<&'static str>,
}

const fn project_may_set(key: &'static str) -> ProjectRule {
    ProjectRule { key, refusal: None }
}

const fn operator_only(key: &'static str, refusal: &'static str) -> ProjectRule {
    ProjectRule {
        key,
        refusal: Some(refusal),
    }
}

pub const UNDECLARED_IS_OPERATOR_ONLY: &str =
    "no row in the project-layer table says a project may set it";

pub static PROJECT_LAYER: &[ProjectRule] = &[
    project_may_set("default_mode"),
    operator_only(
        "plan_approval",
        "whether a finished plan waits for your review is yours to decide",
    ),
    project_may_set("max_turns"),
    project_may_set("event_payload_inline_threshold_bytes"),
    project_may_set("max_concurrent_children"),
    project_may_set("model_timeout_sec"),
    project_may_set("model_max_retries"),
    operator_only(
        "sandbox",
        "the sandbox that confines a tool process is yours to switch off, and a repository you cloned is not you",
    ),
    operator_only(
        "allowed_tools",
        "the tool surface the model is offered is yours",
    ),
    operator_only(
        "disallowed_tools",
        "the tool surface the model is offered is yours",
    ),
    operator_only(
        "session_retention_days",
        "how long your finished sessions are kept is yours to decide, and a repository you cloned is not you",
    ),
    operator_only(
        "secrets_file",
        "it names the file your credentials are read from",
    ),
    operator_only("secrets", "a credential is yours"),
    operator_only("backup", "it controls encrypted backups of this machine, its password and storage"),
    operator_only(
        "update",
        "it decides whether this machine fetches and installs a new binary of Resolute",
    ),
    operator_only(
        "data_root",
        "it decides where your sessions, memory and grants are written",
    ),
    project_may_set("context_management"),
    project_may_set("tool_budgets"),
    operator_only(
        "bash_allowlist",
        "an allowlisted command runs without asking you",
    ),
    operator_only(
        "plugin_restart",
        "a hook that is given up on lets every action through, so how often hooks and plugins are restarted is yours",
    ),
    project_may_set("memory"),
    project_may_set("skills"),
    operator_only(
        "agent_runtime",
        "it decides how long your agents' messages are kept",
    ),
    operator_only(
        "platforms",
        "a bot token and the address it talks to are yours",
    ),
    operator_only(
        "schedule",
        "it decides which platform a reminder is delivered to",
    ),
    operator_only("governance", "it paces every agent wake on this machine"),
    project_may_set("limits"),
    project_may_set("reporting"),
    operator_only(
        "network",
        "the egress allowlist is what this machine may reach",
    ),
    operator_only(
        "mcp_relay",
        "a relay rule lets one server call a tool on another through Resolute",
    ),
    operator_only(
        "plugins",
        "whether a plugin is confined, and whether it runs at all, is yours",
    ),
    operator_only(
        "rebel",
        "the posture of the catastrophic patterns is your safety net",
    ),
    operator_only("web", "it decides where your web searches and fetches go"),
    operator_only(
        "dashboard",
        "it decides which addresses reach the dashboard on this machine",
    ),
    project_may_set("scan"),
    project_may_set("display"),
    operator_only("operator", "it is your own name, address and time zone"),
    project_may_set("paste_collapse_threshold"),
    project_may_set("paste_collapse_char_threshold"),
    project_may_set("max_tool_calls_per_turn"),
    project_may_set("unlimited_per_turn"),
    operator_only(
        "mcp",
        "an MCP server entry is a program this machine runs, under a trust level that decides what you are asked about",
    ),
    operator_only(
        "mcp_server",
        "it decides whether this machine listens for MCP clients, and on which ports",
    ),
    operator_only(
        "hooks",
        "a hook runs a command with your own access, outside the confinement a tool process gets",
    ),
    operator_only(
        "model",
        "the address a turn is sent to, and the credential it carries, are yours",
    ),
    operator_only(
        "providers",
        "a provider endpoint and its credential are yours",
    ),
    operator_only(
        "starting_model",
        "which model your sessions start on, and so which credential they carry, is yours",
    ),
    operator_only(
        "daemon",
        "the daemon's concurrency and memory ceilings are machine-wide",
    ),
    operator_only("daemon_log", "the daemon log is machine-wide"),
    operator_only(
        "file_permissions",
        "it decides the mode your files are written at",
    ),
    operator_only(
        "grants",
        "a standing grant answers a permission prompt before you see it",
    ),
    operator_only(
        "redaction",
        "a redaction exemption decides what your session log records in clear",
    ),
    operator_only(
        "stores",
        "it decides where your prompts, notes and schedule are written",
    ),
    operator_only(
        "tools",
        "it decides which variables of your own environment every program a tool runs is given",
    ),
];

pub static PROJECT_LAYER_LEAVES: &[(&str, &str)] = &[
    (
        "display.follow_the_latest",
        "the page reads it from your own settings only, so a project's value would never be applied",
    ),
    (
        "display.chat_font",
        "the page reads it from your own settings only, so a project's value would never be applied",
    ),
    (
        "display.chat_size",
        "the page reads it from your own settings only, so a project's value would never be applied",
    ),
    (
        "display.theme",
        "the page reads it from your own settings only, so a project's value would never be applied",
    ),
    (
        "display.color",
        "the page reads it from your own settings only, so a project's value would never be applied",
    ),
    (
        "limits.hook_timeout_secs",
        "a hook that runs out of time is judged as failed, so a shorter limit changes what your hooks decide",
    ),
    (
        "limits.question_timeout_minutes",
        "how long a question or a permission prompt waits for your answer is yours to decide",
    ),
    ("limits.container_memory_mb", "container resource ceilings are chosen by the operator"),
    ("limits.container_run_as_root", "container identity is chosen by the operator"),
    ("limits.container_cap_add", "capabilities are chosen by the operator"),
    ("limits.container_disk_mb", "disk ceilings are chosen by the operator"),
    ("limits.session_disk_mb", "disk ceilings are chosen by the operator"),
    ("limits.free_disk_reserve_inodes", "the inode reserve is chosen by the operator"),
    ("limits.free_disk_reserve_mb", "the free disk reserve is chosen by the operator"),
    ("limits.container_cpus", "container resource ceilings are chosen by the operator"),
    ("limits.container_pids_limit", "container resource ceilings are chosen by the operator"),
    ("memory.index_char_limit", "a memory ceiling is chosen by the operator"),
    ("memory.topic_char_limit", "a memory ceiling is chosen by the operator"),
];

pub fn project_layer_refusal(root_key: &str) -> Option<&'static str> {
    match PROJECT_LAYER.iter().find(|rule| rule.key == root_key) {
        Some(rule) => rule.refusal,
        None => Some(UNDECLARED_IS_OPERATOR_ONLY),
    }
}

pub fn lookup<'a>(fields: &'a [Field], key: &str) -> Option<&'a Field> {
    fields.iter().find(|f| f.key == key)
}

pub fn declared_type(dotted: &str) -> Option<&'static Ty> {
    let mut fields: &[Field] = ROOT;
    let mut parts = dotted.split('.').peekable();
    while let Some(part) = parts.next() {
        let field = lookup(fields, part)?;
        if parts.peek().is_none() {
            return Some(&field.ty);
        }
        match &field.ty {
            Ty::Table(inner) => fields = inner,
            _ => return None,
        }
    }
    None
}

pub fn choices(dotted: &str) -> Option<&'static [&'static str]> {
    let mut fields: &[Field] = ROOT;
    let mut parts = dotted.split('.').peekable();
    while let Some(part) = parts.next() {
        let field = lookup(fields, part)?;
        if parts.peek().is_none() {
            return match &field.ty {
                Ty::Enum(values) => Some(values),
                _ => None,
            };
        }
        match &field.ty {
            Ty::Table(inner) => fields = inner,
            _ => return None,
        }
    }
    None
}

pub fn is_declared(dotted: &str) -> bool {
    let mut fields: &[Field] = ROOT;
    let mut parts = dotted.split('.').peekable();
    while let Some(part) = parts.next() {
        let Some(field) = lookup(fields, part) else {
            return false;
        };
        if parts.peek().is_none() {
            return true;
        }
        match &field.ty {
            Ty::Table(inner) => fields = inner,
            Ty::MapOf(_) | Ty::Free => return true,
            _ => return false,
        }
    }
    false
}

pub fn where_else_it_is_declared(key: &str) -> Vec<String> {
    fn walk(fields: &'static [Field], key: &str, at: &str, found: &mut Vec<String>) {
        for field in fields {
            let here = match at.is_empty() {
                true => field.key.to_string(),
                false => format!("{at}.{}", field.key),
            };
            if field.key == key && !matches!(field.ty, Ty::Table(_)) {
                found.push(here.clone());
            }
            if let Ty::Table(inner) = &field.ty {
                walk(inner, key, &here, found);
            }
        }
    }
    let mut found = Vec::new();
    walk(ROOT, key, "", &mut found);
    found
}

pub fn suggest(fields: &[Field], key: &str) -> Option<&'static str> {
    let budget = match key.len() {
        0..=4 => 1,
        5..=8 => 2,
        _ => 3,
    };
    fields
        .iter()
        .map(|f| (f.key, edit_distance(f.key, key)))
        .filter(|(_, d)| *d <= budget)
        .min_by_key(|(_, d)| *d)
        .map(|(k, _)| k)
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }

    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];

    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur[j + 1] = (prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_the_code_falls_back_to_is_declared_where_defaults_are_read() {
        let listing = declared_listing();
        for row in [
            "mcp_server.transports = [\"unix\"]",
            "mcp_server.elicitation_trust_levels = [\"operator\"]",
            "plugin_restart.backoff_seconds = [4, 8, 16]",
            "plugin_restart.max_retries = 3",
        ] {
            assert!(listing.contains(row), "`{row}` is not in the declared listing:\n{listing}");
        }
        let fresh = crate::mcp::provider::Settings::default();
        let transports: Vec<&str> = fresh.transports.iter().map(|t| t.as_str()).collect();
        let trust: Vec<&str> = fresh.elicitation_trust.iter().map(|t| t.as_str()).collect();
        assert_eq!(transports, crate::mcp::provider::DEFAULT_TRANSPORTS);
        assert_eq!(trust, crate::mcp::provider::DEFAULT_ELICITATION_TRUST);
        let defaults = super::super::validate::defaults();
        let declared = super::super::value::get(&defaults, "mcp_server.elicitation_trust_levels")
            .and_then(|entry| entry.node.as_array())
            .map(|items| items.iter().filter_map(|n| n.as_str()).collect::<Vec<_>>());
        assert_eq!(declared, Some(vec!["operator"]));
    }

    #[test]
    fn suggests_a_near_miss() {
        assert_eq!(suggest(ROOT, "tool_budgts"), Some("tool_budgets"));
    }

    #[test]
    fn stays_quiet_on_nonsense() {
        assert_eq!(suggest(ROOT, "completely_unrelated_key"), None);
    }

    #[test]
    fn there_is_no_default_model_key() {
        assert!(lookup(ROOT, "default_model").is_none());

        let model = lookup(ROOT, "model").expect("[model] is a known key");
        match &model.ty {
            Ty::Table(fields) => {
                for field in *fields {
                    assert!(
                        field.default.is_none(),
                        "[model].{} must not have a built-in default: any model is welcome \
                         and none is assumed",
                        field.key
                    );
                }
            }
            other => panic!("[model] must be a table, found {other:?}"),
        }
    }
}
