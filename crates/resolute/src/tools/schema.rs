use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArgTy {
    Str,
    Bool,
    Int { min: Option<i64>, max: Option<i64> },
    Enum(&'static [&'static str]),
    StrArray,
    ObjectArray,
    Map,
    Any,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArgDefault {
    Str(&'static str),
    Int(i64),
    Bool(bool),
}

const GLOB_SYNTAX: &str = "Matched against each file's path from `path`: `*` and `?` stay \
     within one directory, `**` spans any number of directories, `[a-z]`, `[A-Z0-9]` and `[!a]` \
     match one character, and `{ts,tsx}` matches either. `*.rs` is the top directory only; \
     `**/*.rs` is every depth.";

pub fn arg_note(tool: &str, arg: &str) -> Option<&'static str> {
    match (tool, arg) {
        ("Orchestrate", "command") => Some(crate::tools::orchestrate::COMMAND_NOTE),
        ("Process" | "Orchestrate", "reason") => Some("Your explanation, recorded as model_reason. This never attributes a control to a canary rule."),
        ("Canary", "name") => Some("A canary name or the canary_id returned by any create path."),
        ("Canary", "reason") => Some("For `kill`: why the canary is being stopped, recorded with it."),
        ("Glob", "pattern") => Some(GLOB_SYNTAX),
        ("Project", "checks") => Some(
            "For `add` under a goal: a list of strings, each one thing that must be true for \
             the card to be done, such as [\"tests pass\", \"manual updated\"]. A goal takes none.",
        ),
        ("Project", "person_checks") => Some(
            "For `add`: checks only a person can pass, such as a review; a list of strings like `checks`.",
        ),
        ("Bash", "timeout") => Some(
            "Foreground calls only; timeout with background:true is refused. Seconds, not milliseconds; from 1 to 86400. Setting this requests a hard limit, held \
             to `limits.tool_wall_time_max_secs` when the operator set that ceiling, or 600 seconds otherwise. \
             Without a timeout, after 300 seconds the call returns a notice and a \
             `background_session_id`, and the notice asks for the job's canary. Use Process wait or poll to receive its answer, or \
             Process kill to cancel. A held limit carries `timeout_asked_secs` and `timeout_used_secs`.",
        ),
        ("Bash", "canary") => Some(
            "Required with `background: true`: the job's canary, an object with `expected_sec` (how \
             long the job should take), optional `remind_after_sec` (when to be reminded if it is still \
             running; the expected time if left out), optional `watch` (more alert conditions, such as \
             `disk_full=95`) and optional `interval_sec`. Without it nothing is started.",
        ),
        ("Orchestrate", "canary") => Some(
            "Required for `run`: the container's canary, the same rules as Bash's `canary`. Without it \
             no container is started.",
        ),
        ("Spawn", "model") => Some(
            "Optional installed model manifest ID for the child. Uses that manifest's provider connection. Without it the child uses the parent's model. Unknown models are refused; install them with `resolute models add`. Permission fences, classifier restrictions and budgets remain inherited.",
        ),
        ("Spawn", "canary") => Some(
            "Required with `wait: false`: the child's canary, the same rules as Bash's `canary`. Without \
             it no child is started.",
        ),
        ("Process", "canary") => Some(
            "For action `canary`: the same rules as Bash's `canary`, given to a job that is already \
             running in the background.",
        ),
        ("Process", "session_id") => Some("The background_session_id from a process or pending tool. Pending tools keep their answer for repeated poll or wait; kill requests cancellation."),
        ("Convert", "quality") => Some(
            "`high`, `medium`, `low` or a number from 1 to 100. Read only when ImageMagick \
             (images) or ffmpeg (audio and video) does the conversion; every other converter \
             would ignore it, and the result then says `quality_not_used`.",
        ),
        ("SendMessage", "priority") => Some(
            "0 is normal; 1 or more is urgent, which wakes a sleeping recipient ahead of \
             normal work.",
        ),
        ("Grep", "file_glob") => Some(
            "Which files to search, by the same rules as Glob's `pattern`; a pattern with no `/` \
             is matched against the file name at any depth, so `*.rs` searches every Rust file.",
        ),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arg {
    pub name: &'static str,
    pub ty: ArgTy,
    pub required: bool,
    pub default: Option<ArgDefault>,
    pub selects_class: bool,
}

const fn arg(name: &'static str, ty: ArgTy, required: bool) -> Arg {
    Arg {
        name,
        ty,
        required,
        default: None,
        selects_class: false,
    }
}

const fn defaulted(name: &'static str, ty: ArgTy, default: ArgDefault) -> Arg {
    Arg {
        name,
        ty,
        required: false,
        default: Some(default),
        selects_class: false,
    }
}

const fn selector(name: &'static str, ty: ArgTy) -> Arg {
    Arg {
        name,
        ty,
        required: true,
        default: None,
        selects_class: true,
    }
}

const fn int() -> ArgTy {
    ArgTy::Int {
        min: None,
        max: None,
    }
}

const fn int_range(min: i64, max: i64) -> ArgTy {
    ArgTy::Int {
        min: Some(min),
        max: Some(max),
    }
}

const fn int_min(min: i64) -> ArgTy {
    ArgTy::Int {
        min: Some(min),
        max: None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResultField {
    pub name: &'static str,
    pub conditional: bool,
}

const fn field(name: &'static str) -> ResultField {
    ResultField {
        name,
        conditional: false,
    }
}

const fn sometimes(name: &'static str) -> ResultField {
    ResultField {
        name,
        conditional: true,
    }
}

pub static COMMON_RESULTS: &[ResultField] = &[
    sometimes("background_session_id"),
    sometimes("result_path"),
    sometimes("status"),
    sometimes("notice"),
    sometimes("permission_wait"),
];

pub const PENDING_NOTE: &str = "Any tool may return status running with background_session_id, result_path and notice instead of a completed answer. It is not success or failure yet. Pass background_session_id as Process's session_id with action wait or poll to receive the answer, or action kill to cancel it. Completed answers are kept across repeated reads; a daemon restart says when an answer was lost.";

pub struct ToolSchema {
    pub tool: &'static str,
    pub args: &'static [Arg],
    pub results: &'static [ResultField],
}

static EXTRACT_DEPTH: &[&str] = &["text", "markdown", "raw"];
static GREP_TARGET: &[&str] = &["content", "files"];
static MEMORY_ACTION: &[&str] = &["search", "read", "write", "remove", "list", "identity"];
static MESSAGE_TYPE: &[&str] = &["question", "status", "result", "delegation"];
static GIT_COMMAND: &[&str] = &[
    "status", "log", "diff", "branch", "add", "commit", "checkout", "merge", "stash",
];
static PROCESS_ACTION: &[&str] = &["list", "poll", "wait", "kill", "pause", "resume", "submit", "canary"];
static NOTEBOOK_ACTION: &[&str] = &["read", "edit", "execute"];
static TODO_ACTION: &[&str] = &["create", "update", "read", "complete", "cancel"];
static SCHEDULE_REMIND: &[&str] = &["agent", "operator"];
static SNAPSHOT_ACTION: &[&str] = &["capture", "restore", "list", "writes", "undo"];
static SNAPSHOT_SCOPE: &[&str] = &["files", "git", "processes", "all"];
static SEVERITY_FILTER: &[&str] = &["all", "error", "warning", "info"];
static ORCHESTRATE_ACTION: &[&str] = crate::tools::orchestrate::ACTIONS;
static CANARY_ACTION: &[&str] = crate::tools::canary::ACTIONS;
static CANARY_TARGET_TYPE: &[&str] = crate::tools::canary::TARGET_TYPES;
static CANARY_REPORT_TO: &[&str] = crate::tools::canary::REPORT_TO;

const PROJECT_ACTION: &[&str] = &["board", "report", "log", "add", "assign", "check", "note"];
const SCHEDULE_ACTION: &[&str] = super::schedule::ACTIONS;

const PROJECT_NOTE_KIND: &[&str] = &["note", "ask", "ruling", "handoff", "drop"];

pub static SCHEMAS: &[ToolSchema] = &[
    ToolSchema {
        tool: "Offer",
        args: &[arg("path", ArgTy::Str, true), arg("caption", ArgTy::Str, false)],
        results: &[field("offer_id"), field("name"), field("media_type"), field("bytes"), field("message")],
    },
    ToolSchema {
        tool: "Bash",
        args: &[
            arg("command", ArgTy::Str, true),
            arg("timeout", int_range(1, 86400), false),
            defaulted("background", ArgTy::Bool, ArgDefault::Bool(false)),
            arg("canary", ArgTy::Map, false),
        ],
        results: &[
            field("stdout"),
            field("stderr"),
            field("exit_code"),
            sometimes("timeout_asked_secs"),
            sometimes("timeout_used_secs"),
            sometimes("background_session_id"),
            sometimes("canary"),
            sometimes("files_written"),
        ],
    },
    ToolSchema {
        tool: "Read",
        args: &[
            arg("path", ArgTy::Str, true),
            defaulted("offset", int_min(1), ArgDefault::Int(1)),
            defaulted("limit", int_range(1, 2000), ArgDefault::Int(500)),
        ],
        results: &[
            field("content"),
            field("total_lines"),
            field("file_size"),
            field("truncated"),
            field("is_binary"),
            sometimes("next_offset"),
            field("file_sha256"),
            sometimes("not_utf8"),
            sometimes("extracted_from"),
            sometimes("note"),
        ],
    },
    ToolSchema {
        tool: "Write",
        args: &[
            arg("path", ArgTy::Str, true),
            arg("content", ArgTy::Str, true),
        ],
        results: &[
            field("bytes_written"),
            field("before_hash"),
            field("after_hash"),
            field("is_new_file"),
        ],
    },
    ToolSchema {
        tool: "Edit",
        args: &[
            arg("path", ArgTy::Str, true),
            arg("old_string", ArgTy::Str, true),
            arg("new_string", ArgTy::Str, true),
            defaulted("replace_all", ArgTy::Bool, ArgDefault::Bool(false)),
        ],
        results: &[
            field("diff"),
            field("replacements_made"),
            field("before_hash"),
            field("after_hash"),
        ],
    },
    ToolSchema {
        tool: "Grep",
        args: &[
            arg("pattern", ArgTy::Str, true),
            defaulted("path", ArgTy::Str, ArgDefault::Str(".")),
            defaulted(
                "target",
                ArgTy::Enum(GREP_TARGET),
                ArgDefault::Str("content"),
            ),
            arg("file_glob", ArgTy::Str, false),
            defaulted("context", int_range(0, 20), ArgDefault::Int(0)),
            defaulted("limit", int_min(1), ArgDefault::Int(50)),
        ],
        results: &[
            field("matches"),
            field("total_matches"),
            field("files_matched"),
            field("truncated"),
            sometimes("skipped_directories"),
            sometimes("stopped_after_files"),
            sometimes("links_outside_the_project_not_followed"),
            sometimes("links_to_directories_already_walked"),
            sometimes("stopped_when_the_turn_ran_out_of_time"),
            sometimes("files_too_large_to_search"),
            sometimes("largest_file_searched_bytes"),
            sometimes("files_not_searched_not_utf8"),
            sometimes("lines_cut_to_chars"),
            sometimes("files_that_could_not_be_read"),
            sometimes("directories_below_the_depth_limit"),
            sometimes("depth_limit"),
            sometimes("directories_that_could_not_be_read"),
        ],
    },
    ToolSchema {
        tool: "Glob",
        args: &[
            arg("pattern", ArgTy::Str, true),
            defaulted("path", ArgTy::Str, ArgDefault::Str(".")),
        ],
        results: &[
            field("files"),
            field("total_files"),
            sometimes("skipped_directories"),
            sometimes("stopped_after_files"),
            sometimes("links_outside_the_project_not_followed"),
            sometimes("links_to_directories_already_walked"),
            sometimes("stopped_when_the_turn_ran_out_of_time"),
            sometimes("directories_below_the_depth_limit"),
            sometimes("depth_limit"),
            sometimes("directories_that_could_not_be_read"),
        ],
    },
    ToolSchema {
        tool: "WebSearch",
        args: &[
            arg("query", ArgTy::Str, true),
            defaulted("limit", int_range(1, 20), ArgDefault::Int(10)),
        ],
        results: &[field("results"), field("search")],
    },
    ToolSchema {
        tool: "WebFetch",
        args: &[
            arg("url", ArgTy::Str, true),
            defaulted(
                "extract_depth",
                ArgTy::Enum(EXTRACT_DEPTH),
                ArgDefault::Str("markdown"),
            ),
        ],
        results: &[
            field("content"),
            field("title"),
            field("content_type"),
            field("size"),
            field("truncated"),
        ],
    },
    ToolSchema {
        tool: "AskUser",
        args: &[
            arg("question", ArgTy::Str, true),
            arg("choices", ArgTy::StrArray, false),
            defaulted("allow_free_text", ArgTy::Bool, ArgDefault::Bool(true)),
        ],
        results: &[field("response"), field("response_type")],
    },
    ToolSchema {
        tool: "memory",
        args: &[
            selector("action", ArgTy::Enum(MEMORY_ACTION)),
            arg("query", ArgTy::Str, false),
            arg("topic", ArgTy::Str, false),
            arg("description", ArgTy::Str, false),
            arg("content", ArgTy::Str, false),
            arg("partition", ArgTy::Str, false),
            arg("type", ArgTy::Enum(crate::memory::TYPES), false),
        ],
        results: &[
            sometimes("results"),
            sometimes("content"),
            sometimes("success"),
        ],
    },
    ToolSchema {
        tool: "Spawn",
        args: &[
            arg("goal", ArgTy::Str, true),
            arg("model", ArgTy::Str, false),
            arg("context", ArgTy::Str, false),
            arg("mode", ArgTy::Str, false),
            arg("gate", ArgTy::Str, false),
            defaulted("max_turns", int_min(1), ArgDefault::Int(50)),
            defaulted("timeout_sec", int_min(1), ArgDefault::Int(600)),
            defaulted("wait", ArgTy::Bool, ArgDefault::Bool(true)),
            arg("canary", ArgTy::Map, false),
        ],
        results: &[
            field("child_session_id"),
            sometimes("report"),
            field("status"),
            sometimes("canary"),
        ],
    },
    ToolSchema {
        tool: "SendMessage",
        args: &[
            arg("recipient", ArgTy::Str, true),
            arg("message_type", ArgTy::Enum(MESSAGE_TYPE), true),
            arg("content", ArgTy::Str, true),
            defaulted("priority", int(), ArgDefault::Int(0)),
        ],
        results: &[
            field("delivered"),
            field("delivery"),
            sometimes("displaced"),
            sometimes("note"),
        ],
    },
    ToolSchema {
        tool: "FindTools",
        args: &[
            arg("query", ArgTy::Str, true),
            arg("server", ArgTy::Str, false),
        ],
        results: &[
            field("content"),
            field("loaded"),
        ],
    },
    ToolSchema {
        tool: "Retrieve",
        args: &[
            arg("seq", int_min(0), true),
            defaulted(
                "mode",
                ArgTy::Enum(&["full", "outline", "search", "span", "release"]),
                ArgDefault::Str("full"),
            ),
            arg("query", ArgTy::Str, false),
            arg("from_line", int_min(1), false),
            defaulted("lines", int_min(1), ArgDefault::Int(200)),
        ],
        results: &[
            field("event"),
            field("staleness_verdict"),
            field("mode"),
            sometimes("superseding_write_seq"),
            sometimes("total_lines"),
            sometimes("total_bytes"),
            sometimes("shape"),
            sometimes("outline"),
            sometimes("match_count"),
            sometimes("matches"),
            sometimes("matches_omitted"),
            sometimes("from_line"),
            sometimes("to_line"),
            sometimes("content"),
            sometimes("next_line"),
            sometimes("retrieval_advice"),
            sometimes("released"),
            sometimes("tokens_freed"),
        ],
    },
    ToolSchema {
        tool: "Patch",
        args: &[
            arg("path", ArgTy::Str, true),
            arg("patch", ArgTy::Str, true),
        ],
        results: &[
            field("hunks_applied"),
            field("hunks_rejected"),
            field("before_hash"),
            field("after_hash"),
            field("syntax_check"),
            field("syntax_detail"),
        ],
    },
    ToolSchema {
        tool: "Tree",
        args: &[
            defaulted("path", ArgTy::Str, ArgDefault::Str(".")),
            defaulted("depth", int_range(1, 10), ArgDefault::Int(3)),
            defaulted("include_files", ArgTy::Bool, ArgDefault::Bool(true)),
        ],
        results: &[
            field("tree"),
            field("total_files"),
            field("total_dirs"),
            field("total_size"),
            sometimes("links_outside_the_project_not_followed"),
            sometimes("links_to_directories_already_walked"),
            sometimes("stopped_when_the_turn_ran_out_of_time"),
            sometimes("directories_below_the_depth_not_opened"),
        ],
    },
    ToolSchema {
        tool: "Diff",
        args: &[
            arg("source", ArgTy::Str, true),
            arg("target", ArgTy::Str, true),
            defaulted("context_lines", int_min(0), ArgDefault::Int(3)),
        ],
        results: &[
            field("diff"),
            field("entries"),
            field("is_identical"),
            sometimes("stopped_when_the_turn_ran_out_of_time"),
        ],
    },
    ToolSchema {
        tool: "Git",
        args: &[
            selector("command", ArgTy::Enum(GIT_COMMAND)),
            arg("args", ArgTy::StrArray, false),
        ],
        results: &[field("output")],
    },
    ToolSchema {
        tool: "Process",
        args: &[
            arg("action", ArgTy::Enum(PROCESS_ACTION), true),
            arg("reason", ArgTy::Str, false),
            arg("session_id", ArgTy::Str, false),
            arg("data", ArgTy::Str, false),
            defaulted("timeout", int_range(1, 3600), ArgDefault::Int(120)),
            arg("canary", ArgTy::Map, false),
        ],
        results: &[
            sometimes("paused"),
            sometimes("reason"),
            sometimes("model_reason"),
            sometimes("canary_rule"),
            sometimes("processes"),
            sometimes("output"),
            sometimes("exit_code"),
            sometimes("status"),
            sometimes("killed"),
            sometimes("accepted"),
            sometimes("canary_id"),
            sometimes("expected_sec"),
            sometimes("remind_after_sec"),
        ],
    },
    ToolSchema {
        tool: "Notebook",
        args: &[
            arg("path", ArgTy::Str, true),
            selector("action", ArgTy::Enum(NOTEBOOK_ACTION)),
            arg("cell_index", int_min(0), false),
            arg("content", ArgTy::Str, false),
            arg("kernel", ArgTy::Str, false),
        ],
        results: &[
            sometimes("cells"),
            sometimes("cell_index"),
            sometimes("before_hash"),
            sometimes("after_hash"),
            sometimes("outputs"),
            sometimes("execution_count"),
        ],
    },
    ToolSchema {
        tool: "CodeExec",
        args: &[
            arg("code", ArgTy::Str, true),
            defaulted("language", ArgTy::Str, ArgDefault::Str("python")),
            arg("timeout", int(), false),
        ],
        results: &[
            field("stdout"),
            field("stderr"),
            sometimes("return_value"),
            field("execution_time_ms"),
        ],
    },
    ToolSchema {
        tool: "Todo",
        args: &[
            arg("action", ArgTy::Enum(TODO_ACTION), true),
            arg("tasks", ArgTy::ObjectArray, false),
        ],
        results: &[field("task_list")],
    },
    ToolSchema {
        tool: "Snapshot",
        args: &[
            selector("action", ArgTy::Enum(SNAPSHOT_ACTION)),
            arg("name", ArgTy::Str, false),
            defaulted("scope", ArgTy::Enum(SNAPSHOT_SCOPE), ArgDefault::Str("all")),
            arg("file", ArgTy::Str, false),
            arg("seq", int_min(1), false),
            arg("cascade", ArgTy::Bool, false),
        ],
        results: &[
            sometimes("snapshot_id"),
            sometimes("summary"),
            sometimes("files_reverted"),
            sometimes("files_written"),
            sometimes("snapshots"),
            sometimes("writes"),
            sometimes("restored"),
        ],
    },
    ToolSchema {
        tool: "Convert",
        args: &[
            arg("source", ArgTy::Str, true),
            arg("target_format", ArgTy::Str, true),
            arg("target_path", ArgTy::Str, false),
            arg("quality", ArgTy::Str, false),
        ],
        results: &[
            field("output_path"),
            field("bytes_converted"),
            field("format_details"),
            sometimes("quality_not_used"),
        ],
    },
    ToolSchema {
        tool: "Scan",
        args: &[
            arg("path", ArgTy::Str, true),
            arg("analyzers", ArgTy::StrArray, false),
            defaulted(
                "severity_filter",
                ArgTy::Enum(SEVERITY_FILTER),
                ArgDefault::Str("all"),
            ),
        ],
        results: &[field("findings"), field("summary")],
    },
    ToolSchema {
        tool: "Orchestrate",
        args: &[
            selector("action", ArgTy::Enum(ORCHESTRATE_ACTION)),
            arg("reason", ArgTy::Str, false),
            arg("image", ArgTy::Str, false),
            arg("command", ArgTy::Str, false),
            arg("container_id", ArgTy::Str, false),
            arg("ports", ArgTy::Map, false),
            arg("volumes", ArgTy::Map, false),
            arg("canary", ArgTy::Map, false),
        ],
        results: &[
            sometimes("paused"),
            sometimes("reason"),
            sometimes("model_reason"),
            sometimes("canary_id"),
            sometimes("canary_rule"),
            sometimes("image_id"),
            sometimes("success"),
            sometimes("container_id"),
            sometimes("status"),
            sometimes("runtime"),
            sometimes("logs"),
            sometimes("logs_note"),
            sometimes("status_note"),
            sometimes("stopped"),
            sometimes("state"),
            sometimes("config"),
            sometimes("network"),
            sometimes("exit_code"),
            sometimes("stdout"),
            sometimes("stderr"),
            sometimes("canary"),
        ],
    },
    ToolSchema {
        tool: "Canary",
        args: &[
            selector("action", ArgTy::Enum(CANARY_ACTION)),
            arg("name", ArgTy::Str, false),
            arg("target_type", ArgTy::Enum(CANARY_TARGET_TYPE), false),
            arg("target", ArgTy::Str, false),
            arg("interval_sec", int_min(5), false),
            arg("metrics", ArgTy::StrArray, false),
            arg("extract_pattern", ArgTy::Str, false),
            arg("alert_conditions", ArgTy::StrArray, false),
            arg("completion_criteria", ArgTy::StrArray, false),
            arg("reason", ArgTy::Str, false),
            defaulted(
                "report_to",
                ArgTy::Enum(CANARY_REPORT_TO),
                ArgDefault::Str("session"),
            ),
        ],
        results: &[
            sometimes("canary_id"),
            sometimes("status"),
            sometimes("canaries"),
            sometimes("metrics_snapshot"),
            sometimes("alerts"),
            sometimes("killed"),
            sometimes("updated"),
            sometimes("cleared"),
        ],
    },
    ToolSchema {
        tool: "Schedule",
        args: &[
            selector("action", ArgTy::Enum(SCHEDULE_ACTION)),
            arg("id", int_min(1), false),
            arg("title", ArgTy::Str, false),
            arg("color", ArgTy::Str, false),
            arg("version", ArgTy::Str, false),
            arg("starts", ArgTy::Str, false),
            arg("duration_secs", int_min(0), false),
            arg("all_day", ArgTy::Bool, false),
            arg("repeat", ArgTy::Str, false),
            arg("reminder_secs", int_min(0), false),
            arg("remind", ArgTy::Enum(SCHEDULE_REMIND), false),
            arg("location", ArgTy::Str, false),
            arg("notes", ArgTy::Str, false),
            arg("zone", ArgTy::Str, false),
            arg("from", ArgTy::Str, false),
            arg("to", ArgTy::Str, false),
            arg("at", ArgTy::Str, false),
            arg("count", int_min(1), false),
        ],
        results: &[
            sometimes("id"),
            sometimes("events"),
            sometimes("occurrences"),
            sometimes("reminders"),
            sometimes("deleted"),
            sometimes("title"),
            sometimes("location"),
            sometimes("notes"),
            sometimes("color"),
            sometimes("starts_at"),
            sometimes("duration_secs"),
            sometimes("all_day"),
            sometimes("repeat"),
            sometimes("repeat_reading"),
            sometimes("reminder_secs"),
            sometimes("zone"),
            sometimes("reminds"),
            sometimes("created_at"),
            sometimes("updated_at"),
        ],
    },
    ToolSchema {
        tool: "Project",
        args: &[
            selector("action", ArgTy::Enum(PROJECT_ACTION)),
            arg("title", ArgTy::Str, false),
            arg("parent", ArgTy::Str, false),
            arg("detail", ArgTy::Str, false),
            arg("checks", ArgTy::StrArray, false),
            arg("person_checks", ArgTy::StrArray, false),
            arg("blocks", ArgTy::StrArray, false),
            arg("card", ArgTy::Str, false),
            arg("owner", ArgTy::Map, false),
            arg("session_id", ArgTy::Str, false),
            arg("index", int_min(0), false),
            arg("passed", ArgTy::Bool, false),
            arg("proof", ArgTy::Str, false),
            arg("text", ArgTy::Str, false),
            arg("kind", ArgTy::Enum(PROJECT_NOTE_KIND), false),
            arg("options", ArgTy::StrArray, false),
            arg("to", ArgTy::Str, false),
            arg("answers", int_min(1), false),
            arg("shift", int_min(0), false),
            arg("before", int_min(1), false),
            arg("limit", int_min(1), false),
        ],
        results: &[
            sometimes("card"),
            sometimes("seq"),
            sometimes("project"),
            sometimes("progress"),
            sometimes("pace"),
            sometimes("bars"),
            sometimes("needs_you"),
            sometimes("goals"),
            sometimes("owners"),
            sometimes("shifts"),
            sometimes("briefing"),
            sometimes("rulings"),
            sometimes("unreadable"),
            sometimes("goal"),
            sometimes("records"),
            sometimes("asks"),
            sometimes("sessions"),
            sometimes("shift"),
            sometimes("cards"),
            sometimes("more"),
        ],
    },
    ToolSchema {
        tool: "Report",
        args: &[
            arg("metric", ArgTy::Str, true),
            arg("value", ArgTy::Any, true),
        ],
        results: &[
            field("metric"),
            field("value"),
            field("reported_ts"),
            field("reported_seq"),
            field("project"),
        ],
    },
];

pub fn schema(tool: &str) -> Option<&'static ToolSchema> {
    SCHEMAS.iter().find(|s| s.tool == tool)
}

impl ToolSchema {
    pub fn arg(&self, name: &str) -> Option<&'static Arg> {
        self.args.iter().find(|a| a.name == name)
    }

    pub fn selector(&self) -> Option<&'static Arg> {
        self.args.iter().find(|a| a.selects_class)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArgError {
    UnknownTool(String),
    MissingRequired {
        tool: String,
        arg: String,
    },
    WrongType {
        tool: String,
        arg: String,
        expected: &'static str,
        found: &'static str,
    },
    OutOfRange {
        tool: String,
        arg: String,
        value: i64,
        min: Option<i64>,
        max: Option<i64>,
    },
    NotInEnum {
        tool: String,
        arg: String,
        value: String,
        allowed: &'static [&'static str],
    },
    Unknown {
        tool: String,
        arg: String,
    },
    Unreadable {
        tool: String,
        why: String,
    },
    NotAnObject {
        tool: String,
    },
}

impl std::fmt::Display for ArgError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ArgError::UnknownTool(tool) => write!(f, "Unknown tool '{tool}'."),
            ArgError::MissingRequired { tool, arg } => {
                write!(f, "{tool}: missing required argument '{arg}'.")
            }
            ArgError::WrongType {
                tool,
                arg,
                expected,
                found,
            } => write!(
                f,
                "{tool}: argument '{arg}' must be {expected}, found {found}."
            ),
            ArgError::OutOfRange {
                tool,
                arg,
                value,
                min,
                max,
            } => {
                write!(f, "{tool}: argument '{arg}' is {value}, outside ")?;
                match (min, max) {
                    (Some(lo), Some(hi)) => write!(f, "the range {lo} to {hi}."),
                    (Some(lo), None) => write!(f, "the minimum of {lo}."),
                    (None, Some(hi)) => write!(f, "the maximum of {hi}."),
                    (None, None) => write!(f, "its range."),
                }
            }
            ArgError::NotInEnum {
                tool,
                arg,
                value,
                allowed,
            } => write!(
                f,
                "{tool}: argument '{arg}' is '{value}', not one of: {}.",
                allowed.join(", ")
            ),
            ArgError::Unknown { tool, arg } => {
                write!(f, "{tool}: '{arg}' is not an argument of this tool.")
            }
            ArgError::Unreadable { tool, why } => write!(f, "{tool}: {}", unreadable_arguments(why)),
            ArgError::NotAnObject { tool } => {
                write!(f, "{tool}: arguments must be a JSON object.")
            }
        }
    }
}

pub fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "an integer",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

fn expected_name(ty: &ArgTy) -> &'static str {
    match ty {
        ArgTy::Str => "a string",
        ArgTy::Bool => "a boolean",
        ArgTy::Int { .. } => "an integer",
        ArgTy::Enum(_) => "a string",
        ArgTy::StrArray => "an array of strings",
        ArgTy::ObjectArray => "an array of objects",
        ArgTy::Map => "an object",
        ArgTy::Any => "any value",
    }
}

fn check_value(tool: &str, spec: &Arg, value: &Value) -> Result<(), ArgError> {
    let wrong = || ArgError::WrongType {
        tool: tool.to_string(),
        arg: spec.name.to_string(),
        expected: expected_name(&spec.ty),
        found: type_name(value),
    };

    match &spec.ty {
        ArgTy::Any => Ok(()),
        ArgTy::Str => value.as_str().map(|_| ()).ok_or_else(wrong),
        ArgTy::Bool => value.as_bool().map(|_| ()).ok_or_else(wrong),
        ArgTy::Map => value.as_object().map(|_| ()).ok_or_else(wrong),
        ArgTy::Int { min, max } => {
            let n = value.as_i64().ok_or_else(wrong)?;
            let below = min.is_some_and(|lo| n < lo);
            let above = max.is_some_and(|hi| n > hi);
            if below || above {
                return Err(ArgError::OutOfRange {
                    tool: tool.to_string(),
                    arg: spec.name.to_string(),
                    value: n,
                    min: *min,
                    max: *max,
                });
            }
            Ok(())
        }
        ArgTy::Enum(allowed) => {
            let s = value.as_str().ok_or_else(wrong)?;
            if allowed.contains(&s) {
                Ok(())
            } else {
                Err(ArgError::NotInEnum {
                    tool: tool.to_string(),
                    arg: spec.name.to_string(),
                    value: s.to_string(),
                    allowed,
                })
            }
        }
        ArgTy::StrArray => {
            let items = value.as_array().ok_or_else(wrong)?;
            if items.iter().all(Value::is_string) {
                Ok(())
            } else {
                Err(wrong())
            }
        }
        ArgTy::ObjectArray => {
            let items = value.as_array().ok_or_else(wrong)?;
            if items.iter().all(Value::is_object) {
                Ok(())
            } else {
                Err(wrong())
            }
        }
    }
}

pub fn unreadable_arguments(why: &str) -> String {
    format!("This call's arguments could not be read: {why}. Nothing was run. Send the call again with its arguments as one JSON object.")
}

pub fn validate(tool: &str, args: &Value) -> Result<serde_json::Map<String, Value>, ArgError> {
    if let Some(why) = args.get(crate::gateway::UNREADABLE_ARGUMENTS).and_then(Value::as_str) {
        return Err(ArgError::Unreadable { tool: tool.to_string(), why: why.to_string() });
    }
    let Some(spec) = schema(tool) else {
        return Err(ArgError::UnknownTool(tool.to_string()));
    };
    let Some(given) = args.as_object() else {
        return Err(ArgError::NotAnObject {
            tool: tool.to_string(),
        });
    };

    for (name, value) in given {
        let Some(arg_spec) = spec.arg(name) else {
            return Err(ArgError::Unknown {
                tool: tool.to_string(),
                arg: name.clone(),
            });
        };
        if value.is_null() {
            continue;
        }
        check_value(tool, arg_spec, value)?;
    }

    let mut out = serde_json::Map::new();
    for arg_spec in spec.args {
        let clears_text = tool == "Schedule"
            && given.get("action").and_then(Value::as_str) == Some("update")
            && matches!(arg_spec.name, "title" | "location" | "notes" | "color" | "zone");
        match given.get(arg_spec.name).filter(|v| !v.is_null() || clears_text) {
            Some(value) => {
                out.insert(arg_spec.name.to_string(), value.clone());
            }
            None => {
                if arg_spec.required {
                    return Err(ArgError::MissingRequired {
                        tool: tool.to_string(),
                        arg: arg_spec.name.to_string(),
                    });
                }
                if let Some(default) = arg_spec.default {
                    out.insert(arg_spec.name.to_string(), default_value(default));
                }
            }
        }
    }
    Ok(out)
}

fn default_value(default: ArgDefault) -> Value {
    match default {
        ArgDefault::Str(s) => Value::String(s.to_string()),
        ArgDefault::Int(n) => Value::from(n),
        ArgDefault::Bool(b) => Value::Bool(b),
    }
}

pub fn selected_action(tool: &str, args: &serde_json::Map<String, Value>) -> Option<String> {
    if tool == "Git" && args.get("command").and_then(Value::as_str) == Some("branch") {
        let extra = args.get("args").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>();
        if super::inspect::writes_under_a_reading_command("branch", &extra).is_some() { return Some("branch_write".into()); }
    }
    let selector = schema(tool)?.selector()?;
    args.get(selector.name)?.as_str().map(str::to_string)
}

pub fn action_requirements(tool: &str) -> &'static [(&'static str, &'static [&'static str])] {
    match tool {
        "Snapshot" => &[("capture", &["name"]), ("restore", &["name"]), ("list", &[]), ("writes", &[]), ("undo", &[])],
        "Notebook" => &[("read", &[]), ("edit", &["cell_index", "content"]), ("execute", &["cell_index"])],
        "Process" => &[("list", &[]), ("poll", &["session_id"]), ("wait", &["session_id"]), ("kill", &["session_id"]), ("pause", &["session_id"]), ("resume", &["session_id"]), ("submit", &["session_id", "data"]), ("canary", &["session_id"])],
        "Canary" => &[("create", &["name", "target_type", "target", "interval_sec"]), ("poll", &["name"]), ("kill", &["name"]), ("update", &["name"]), ("clear", &["name"]), ("list", &[])],
        _ => &[],
    }
}

pub fn required_action_args(tool: &str, action: &str) -> Option<&'static [&'static str]> {
    action_requirements(tool).iter().find(|(named, _)| *named == action).map(|(_, fields)| *fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_model_is_told_an_argument_takes_is_what_the_code_uses() {
        for (tool, args) in [
            ("WebSearch", json!({"query": "q", "limit": 21})),
            ("Grep", json!({"pattern": "x", "context": 21})),
            ("Process", json!({"action": "wait", "timeout": 3601})),
        ] {
            assert!(validate(tool, &args).is_err(), "{tool} {args} passes validation, and the code uses less than it was told it could ask for");
        }
        for (tool, args) in [
            ("WebSearch", json!({"query": "q", "limit": 20})),
            ("Grep", json!({"pattern": "x", "context": 20})),
            ("Process", json!({"action": "wait", "timeout": 3600})),
        ] {
            assert!(validate(tool, &args).is_ok(), "{tool} {args} is what the code uses and was refused");
        }
        let filled = validate("Process", &json!({"action": "wait"})).unwrap();
        assert_eq!(filled.get("timeout"), Some(&json!(120)), "the wait the code takes when none is given is not stated: {filled:?}");
    }
    use crate::tools::{Declared, NATIVE};
    use serde_json::json;

    fn ok(tool: &str, args: Value) -> serde_json::Map<String, Value> {
        validate(tool, &args).unwrap_or_else(|e| panic!("{tool}: {e}"))
    }

    fn err(tool: &str, args: Value) -> ArgError {
        validate(tool, &args).expect_err("should have been refused")
    }

    #[test]
    fn every_registered_tool_has_a_schema() {
        for tool in NATIVE {
            assert!(
                schema(tool.name).is_some(),
                "no declared schema for {}",
                tool.name
            );
        }
    }

    #[test]
    fn the_schema_table_is_the_full_twenty_seven() {
        assert_eq!(SCHEMAS.len(), crate::tools::TOTAL_TOOL_SURFACE);
    }

    #[test]
    fn no_tool_is_tabulated_twice() {
        let mut names: Vec<&str> = SCHEMAS.iter().map(|s| s.tool).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(names.len(), before);
    }

    #[test]
    fn every_per_argument_tool_has_exactly_one_selector() {
        for tool in NATIVE
            .iter()
            .filter(|t| t.declared == Declared::PerArgument)
        {
            let spec = schema(tool.name).unwrap();
            let selectors: Vec<&str> = spec
                .args
                .iter()
                .filter(|a| a.selects_class)
                .map(|a| a.name)
                .collect();
            assert_eq!(selectors.len(), 1, "{}: {selectors:?}", tool.name);
        }
    }

    #[test]
    fn no_tool_that_is_typed_at_the_tool_level_has_a_selector() {
        for tool in NATIVE
            .iter()
            .filter(|t| t.declared != Declared::PerArgument)
        {
            let spec = schema(tool.name).unwrap();
            assert!(
                spec.selector().is_none(),
                "{} is not classified per argument",
                tool.name
            );
        }
    }

    #[test]
    fn every_selector_value_resolves_to_a_class() {
        for tool in NATIVE
            .iter()
            .filter(|t| t.declared == Declared::PerArgument)
        {
            let selector = schema(tool.name).unwrap().selector().unwrap();
            let ArgTy::Enum(actions) = selector.ty else {
                panic!("{}: the selector must be an enum", tool.name);
            };
            for action in actions {
                let resolved = crate::tools::layer_zero(tool.name, Some(action));
                assert_ne!(
                    resolved,
                    crate::tools::LayerZero::UnknownAction,
                    "{} {action} validates but does not classify",
                    tool.name
                );
            }
        }
    }

    #[test]
    fn the_canary_interval_floor_is_the_one_the_safeguards_enforce() {
        let spec = schema("Canary").unwrap().arg("interval_sec").unwrap();
        let ArgTy::Int { min: Some(min), .. } = spec.ty else {
            panic!("interval_sec has a minimum");
        };
        assert_eq!(min as u32, crate::tools::canary::MIN_INTERVAL_SEC);
    }

    #[test]
    fn an_unknown_tool_stops_before_anything_else() {
        assert_eq!(
            err("NoSuchTool", json!({"anything": 1})),
            ArgError::UnknownTool("NoSuchTool".into())
        );
    }

    #[test]
    fn a_missing_required_argument_is_named() {
        let e = err("Write", json!({"path": "a.txt"}));
        assert_eq!(
            e,
            ArgError::MissingRequired {
                tool: "Write".into(),
                arg: "content".into()
            }
        );
        assert!(e.to_string().contains("content"), "{e}");
    }

    #[test]
    fn every_json_shape_has_exactly_one_name() {
        for (value, name) in [
            (Value::Null, "null"),
            (Value::Bool(true), "a boolean"),
            (Value::from(7), "an integer"),
            (Value::from(1.5), "a number"),
            (Value::from("x"), "a string"),
            (Value::Array(Vec::new()), "an array"),
            (Value::Object(serde_json::Map::new()), "an object"),
        ] {
            assert_eq!(
                type_name(&value),
                name,
                "this is the one place these words are chosen. Every message that \
                 names what a caller sent derives them from here, so a change made \
                 without changing this test reaches the caller unreviewed."
            );
        }
    }

    #[test]
    fn a_wrong_type_says_what_was_expected_and_what_arrived() {
        let e = err("Read", json!({"path": "a.txt", "offset": "one"}));
        let message = e.to_string();
        assert!(message.contains("offset"), "{message}");
        assert!(message.contains("integer"), "{message}");
        assert!(message.contains("string"), "{message}");
    }

    #[test]
    fn an_out_of_range_value_names_the_bound_it_broke() {
        let e = err("Read", json!({"path": "a.txt", "limit": 5000}));
        assert_eq!(
            e,
            ArgError::OutOfRange {
                tool: "Read".into(),
                arg: "limit".into(),
                value: 5000,
                min: Some(1),
                max: Some(2000)
            }
        );
        assert!(e.to_string().contains("2000"), "{e}");
    }

    #[test]
    fn a_value_outside_an_enum_lists_the_ones_that_would_work() {
        let e = err(
            "WebFetch",
            json!({"url": "http://x", "extract_depth": "pdf"}),
        );
        let message = e.to_string();
        for allowed in ["text", "markdown", "raw"] {
            assert!(message.contains(allowed), "{message}");
        }
    }

    #[test]
    fn an_argument_the_tool_does_not_define_is_refused_not_ignored() {
        let e = err("Glob", json!({"pattern": "*.rs", "recursive": true}));
        assert_eq!(
            e,
            ArgError::Unknown {
                tool: "Glob".into(),
                arg: "recursive".into()
            }
        );
    }

    #[test]
    fn arguments_have_to_be_an_object() {
        assert_eq!(
            validate("Read", &json!(["a.txt"])).unwrap_err(),
            ArgError::NotAnObject {
                tool: "Read".into()
            }
        );
    }

    #[test]
    fn defaults_are_filled_in_so_nothing_downstream_has_to_remember_them() {
        let args = ok("Read", json!({"path": "a.txt"}));
        assert_eq!(args["offset"], json!(1));
        assert_eq!(args["limit"], json!(500));
        assert_eq!(args["path"], json!("a.txt"));
    }

    #[test]
    fn an_optional_argument_with_no_default_stays_absent() {
        let args = ok("Grep", json!({"pattern": "fn main"}));
        assert!(!args.contains_key("file_glob"));
        assert_eq!(args["path"], json!("."));
        assert_eq!(args["target"], json!("content"));
    }

    #[test]
    fn an_explicit_null_is_the_same_as_omitting_the_argument() {
        let args = ok("Read", json!({"path": "a.txt", "limit": null}));
        assert_eq!(args["limit"], json!(500), "the default still applies");
    }

    #[test]
    fn a_null_in_a_required_argument_is_still_missing() {
        assert_eq!(
            err("Write", json!({"path": "a.txt", "content": null})),
            ArgError::MissingRequired {
                tool: "Write".into(),
                arg: "content".into()
            }
        );
    }

    #[test]
    fn the_defaults_in_the_table_are_the_declared_defaults() {
        let cases: &[(&str, Value, &str, Value)] = &[
            ("Bash", json!({"command": "ls"}), "background", json!(false)),
            (
                "Edit",
                json!({"path": "a", "old_string": "x", "new_string": "y"}),
                "replace_all",
                json!(false),
            ),
            ("Grep", json!({"pattern": "x"}), "limit", json!(50)),
            ("Grep", json!({"pattern": "x"}), "context", json!(0)),
            ("Glob", json!({"pattern": "*"}), "path", json!(".")),
            ("WebSearch", json!({"query": "x"}), "limit", json!(10)),
            (
                "WebFetch",
                json!({"url": "http://x"}),
                "extract_depth",
                json!("markdown"),
            ),
            (
                "AskUser",
                json!({"question": "?"}),
                "allow_free_text",
                json!(true),
            ),
            ("Spawn", json!({"goal": "g"}), "max_turns", json!(50)),
            ("Spawn", json!({"goal": "g"}), "timeout_sec", json!(600)),
            ("Spawn", json!({"goal": "g"}), "wait", json!(true)),
            (
                "SendMessage",
                json!({"recipient": "a", "message_type": "status", "content": "c"}),
                "priority",
                json!(0),
            ),
            ("Tree", json!({}), "depth", json!(3)),
            ("Tree", json!({}), "include_files", json!(true)),
            ("Tree", json!({}), "path", json!(".")),
            (
                "Diff",
                json!({"source": "a", "target": "b"}),
                "context_lines",
                json!(3),
            ),
            (
                "CodeExec",
                json!({"code": "1+1"}),
                "language",
                json!("python"),
            ),
            (
                "Snapshot",
                json!({"action": "capture"}),
                "scope",
                json!("all"),
            ),
            (
                "Scan",
                json!({"path": "."}),
                "severity_filter",
                json!("all"),
            ),
            (
                "Canary",
                json!({"action": "list"}),
                "report_to",
                json!("session"),
            ),
        ];
        for (tool, args, key, want) in cases {
            let filled = ok(tool, args.clone());
            assert_eq!(&filled[*key], want, "{tool}.{key}");
        }
    }

    #[test]
    fn the_selected_action_is_read_back_for_classification() {
        let args = ok("Git", json!({"command": "status"}));
        assert_eq!(selected_action("Git", &args), Some("status".into()));

        let args = ok("Read", json!({"path": "a"}));
        assert_eq!(selected_action("Read", &args), None, "no selector");
    }

    #[test]
    fn a_git_command_outside_the_curated_set_never_reaches_classification() {
        let e = err("Git", json!({"command": "push"}));
        assert!(matches!(e, ArgError::NotInEnum { .. }), "{e:?}");
    }

    #[test]
    fn every_tool_declares_what_its_result_contains() {
        for spec in SCHEMAS {
            assert!(!spec.results.is_empty(), "{}", spec.tool);
        }
    }

    #[test]
    fn the_file_history_tools_all_return_both_hashes() {
        for tool in ["Write", "Edit", "Patch"] {
            let names: Vec<&str> = schema(tool)
                .unwrap()
                .results
                .iter()
                .map(|r| r.name)
                .collect();
            assert!(names.contains(&"before_hash"), "{tool}");
            assert!(names.contains(&"after_hash"), "{tool}");
        }
    }

    #[test]
    fn a_background_bash_call_returns_the_session_id_that_process_polls() {
        let names: Vec<&str> = schema("Bash")
            .unwrap()
            .results
            .iter()
            .map(|r| r.name)
            .collect();
        assert!(names.contains(&"background_session_id"));
        assert!(
            schema("Process").unwrap().arg("session_id").is_some(),
            "and Process takes it back"
        );
    }
}
