pub fn the_work_a_tool_did_succeeded(
    result: &serde_json::Map<String, serde_json::Value>,
) -> Option<bool> {
    let code = result.get("exit_code")?;
    if code.is_null() {
        return None;
    }
    Some(code.as_i64()? == 0)
}

pub mod ask;
pub mod beneath;
pub mod budget;
pub mod call;
pub mod canary;
pub mod convert;
pub mod exec;
pub mod inspect;
pub mod jobs;
pub mod message;
pub mod notebook;
pub mod orchestrate;
pub mod offer;
pub mod patch;
pub mod paths;
pub mod process;
pub mod project;
pub mod schedule;
pub mod pending;
pub mod report;
pub mod retrieve;
pub mod scan;
pub mod schema;
pub mod snapshot;
pub mod surface;
pub mod todo;
pub mod web;

use crate::sandbox::classifier::Layer;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    pub message: String,
    pub ended_by_sigsys: bool,
    pub stopped_before_it_answered: bool,
    pub partial: Option<serde_json::Map<String, serde_json::Value>>,
}

impl Failed {
    pub fn stopped(message: impl Into<String>, done: &crate::sandbox::run::Completed) -> Failed {
        Failed {
            message: message.into(),
            ended_by_sigsys: done.ended_by_sigsys(),
            stopped_before_it_answered: true,
            partial: done.breach.as_ref().map(|_| done.observed_result()),
        }
    }
}

impl From<String> for Failed {
    fn from(message: String) -> Failed {
        Failed {
            message,
            ended_by_sigsys: false,
            stopped_before_it_answered: false,
            partial: None,
        }
    }
}

impl From<&str> for Failed {
    fn from(message: &str) -> Failed {
        Failed::from(message.to_string())
    }
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

#[derive(Debug)]
pub struct Produced {
    pub result: serde_json::Map<String, serde_json::Value>,
    pub ended_by_sigsys: bool,
}

impl From<serde_json::Map<String, serde_json::Value>> for Produced {
    fn from(result: serde_json::Map<String, serde_json::Value>) -> Produced {
        Produced {
            result,
            ended_by_sigsys: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolClass {
    Evidence,
    Write,
    Neutral,
}

impl ToolClass {
    pub fn as_str(self) -> &'static str {
        match self {
            ToolClass::Evidence => "evidence",
            ToolClass::Write => "write",
            ToolClass::Neutral => "neutral",
        }
    }

    pub fn as_action_class(self) -> crate::events::ActionClass {
        match self {
            ToolClass::Evidence => crate::events::ActionClass::Evidence,
            ToolClass::Write => crate::events::ActionClass::Write,
            ToolClass::Neutral => crate::events::ActionClass::Neutral,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Declared {
    Fixed(ToolClass),
    PerArgument,
    SubClassified,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stubbing {
    None,
    ByContextManager,
    AtIngestion,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeTool {
    pub name: &'static str,
    pub declared: Declared,
    pub stubbing: Stubbing,
    pub summary: &'static str,
}

pub const FIND_TOOLS: &str = "FindTools";

pub const FIND_TOOLS_RESULTS_AT_MOST: usize = 10;

pub static NATIVE: &[NativeTool] = &[
    NativeTool {
        name: "Offer",
        declared: Declared::Fixed(ToolClass::Neutral),
        stubbing: Stubbing::None,
        summary: "Offers a readable file to the operator as a Download, with an inline view for images, audio and video. Files sent by the operator arrive as paths in their message.",
    },
    NativeTool {
        name: "Bash",
        declared: Declared::SubClassified,
        stubbing: Stubbing::None,
        summary: "Executes shell commands after the auto-classifier (6-layer pipeline) and the \
                  bash sub-classifier have passed them. How far a command is confined is the \
                  `Sandbox:` line of the system prompt; it may be partial or off. The universal \
                  fallback when no purpose-built tool fits. A sandboxed command cannot open a local Unix socket; the operator runs such commands in their own terminal. Under namespace confinement Bash hides most of /etc and /var, the package database, system services and sockets; real file owners can appear as nobody. The operator checks host package and service state with resolute doctor and their own shell. Bash /tmp is private to the session, persists across Bash calls and background jobs, and is invisible to Read/Write/Edit; hand files between tools through the project folder.",
    },
    NativeTool {
        name: "Read",
        declared: Declared::Fixed(ToolClass::Evidence),
        stubbing: Stubbing::ByContextManager,
        summary: "Reads file contents by line `offset` and `limit`, with binary detection. \
                  `content` holds the lines themselves without numbers; `next_offset` is the \
                  line to continue from.",
    },
    NativeTool {
        name: "Write",
        declared: Declared::Fixed(ToolClass::Write),
        stubbing: Stubbing::None,
        summary: "Writes full content to a file, replacing existing content, through the file \
                  history system.",
    },
    NativeTool {
        name: "Edit",
        declared: Declared::Fixed(ToolClass::Write),
        stubbing: Stubbing::None,
        summary: "Applies targeted find-and-replace edits using old_string/new_string matching \
                  with fuzzy tolerance.",
    },
    NativeTool {
        name: "Grep",
        declared: Declared::Fixed(ToolClass::Evidence),
        stubbing: Stubbing::ByContextManager,
        summary: "Searches file contents by regex, returning matching lines with file paths \
                  and line numbers. A line longer than 500 characters comes back cut to 500 \
                  (`lines_cut_to_chars` says so); files that are not UTF-8, too large or \
                  unreadable are not searched and are listed by name.",
    },
    NativeTool {
        name: "Glob",
        declared: Declared::Fixed(ToolClass::Evidence),
        stubbing: Stubbing::ByContextManager,
        summary: "Finds files by name pattern without reading contents.",
    },
    NativeTool {
        name: "WebSearch",
        declared: Declared::Fixed(ToolClass::Evidence),
        stubbing: Stubbing::ByContextManager,
        summary: "Queries a search engine and returns ranked results with titles, URLs, and \
                  snippets.",
    },
    NativeTool {
        name: "WebFetch",
        declared: Declared::Fixed(ToolClass::Evidence),
        stubbing: Stubbing::AtIngestion,
        summary: "Retrieves a web page by URL and returns its content as text, with configurable \
                  extraction depth.",
    },
    NativeTool {
        name: "AskUser",
        declared: Declared::Fixed(ToolClass::Neutral),
        stubbing: Stubbing::None,
        summary: "Presents a structured question to the operator (multiple choice or free text) \
                  and pauses the session for a response.",
    },
    NativeTool {
        name: "memory",
        declared: Declared::PerArgument,
        stubbing: Stubbing::None,
        summary: "Agent-controlled file-based memory tool with six actions: search, read, write, \
                  remove, list, and identity, which replaces identity.md with the whole new text \
                  at the operator's request.",
    },
    NativeTool {
        name: "Spawn",
        declared: Declared::Fixed(ToolClass::Neutral),
        stubbing: Stubbing::None,
        summary: "Creates a child session with a declared task, held to the parent's mode policy, \
                  permissions and skill fences. Optional model selects an installed model manifest; without it the child uses the parent's model. Gate progress starts fresh for its selected modes. Returns the child's REPORT.",
    },
    NativeTool {
        name: "SendMessage",
        declared: Declared::Fixed(ToolClass::Neutral),
        stubbing: Stubbing::None,
        summary: "Sends a direct message to another agent via the internal message bus. No \
                  argument chooses how it is delivered: a recipient that is awake takes it \
                  before its next turn, one that is not is woken or reads it later, and the \
                  result says which.",
    },
    NativeTool {
        name: "Retrieve",
        declared: Declared::Fixed(ToolClass::Evidence),
        stubbing: Stubbing::None,
        summary: "Pulls back pruned or stubbed content from the session log, with the staleness \
                  guard checking for superseding writes.",
    },
    NativeTool {
        name: "Patch",
        declared: Declared::Fixed(ToolClass::Write),
        stubbing: Stubbing::None,
        summary: "Applies multi-hunk patches to files using unified diff format, with automatic \
                  syntax checking post-apply.",
    },
    NativeTool {
        name: "Tree",
        declared: Declared::Fixed(ToolClass::Evidence),
        stubbing: Stubbing::ByContextManager,
        summary: "Returns a visual directory tree with file counts, sizes, and depth control, \
                  without reading file contents.",
    },
    NativeTool {
        name: "Diff",
        declared: Declared::Fixed(ToolClass::Evidence),
        stubbing: Stubbing::ByContextManager,
        summary: "Compares two files, two directories, or a file against its committed git \
                  version, returning a structured diff.",
    },
    NativeTool {
        name: "Git",
        declared: Declared::PerArgument,
        stubbing: Stubbing::None,
        summary: "Executes a curated set of git commands (status, log, diff, branch, add, commit, \
                  checkout, merge, stash) through a typed interface, not raw shell.",
    },
    NativeTool {
        name: "Process",
        declared: Declared::Fixed(ToolClass::Neutral),
        stubbing: Stubbing::None,
        summary: "Lists, inspects, and manages background processes started by Bash (list, poll, \
                  wait, kill, pause, resume, submit input, canary).",
    },
    NativeTool {
        name: "Notebook",
        declared: Declared::PerArgument,
        stubbing: Stubbing::None,
        summary: "Reads, edits, and executes Jupyter notebook cells (.ipynb) with structured \
                  cell-level access and output capture. Executing runs the notebook from the \
                  top, from the session's working directory, and returns the requested cell.",
    },
    NativeTool {
        name: "CodeExec",
        declared: Declared::Fixed(ToolClass::Write),
        stubbing: Stubbing::None,
        summary: "Executes Python code in an isolated environment with the project's \
                  dependencies, returning stdout, stderr, return value, and execution time.",
    },
    NativeTool {
        name: "Todo",
        declared: Declared::Fixed(ToolClass::Neutral),
        stubbing: Stubbing::None,
        summary: "Manages a per-session task list: create, update, read, and track status of \
                  tasks with dependency ordering. Each task is an object: `content` (the task), \
                  and optionally `id`, `status` (pending, in_progress, complete, canceled) and \
                  `dependencies` (the ids it waits on).",
    },
    NativeTool {
        name: "Snapshot",
        declared: Declared::PerArgument,
        stubbing: Stubbing::None,
        summary: "Records the project under a name: file contents, git status and running \
                  processes, by `scope`. `restore` writes the recorded files back; files created \
                  since are left in place, and git state and processes are not restored. \
                  Sessions are not recorded. `writes` lists the file writes this session made \
                  (newest first, with `seq`); `undo` puts back what one of them replaced: name \
                  the `file` (its newest write is undone, or the one at `seq`), and `cascade: \
                  true` undoes that write and every later one. An undo is refused when anything \
                  else changed the file since.",
    },
    NativeTool {
        name: "Convert",
        declared: Declared::Fixed(ToolClass::Write),
        stubbing: Stubbing::None,
        summary: "Converts between file formats (markdown/html, csv/json, yaml/toml, pdf/text, \
                  image formats) using a typed interface with format options.",
    },
    NativeTool {
        name: "Scan",
        declared: Declared::Fixed(ToolClass::Write),
        stubbing: Stubbing::None,
        summary: "Runs analyzers that may execute project build scripts, configuration, and plugins and write project files. Requires execution approval.",
    },
    NativeTool {
        name: "Orchestrate",
        declared: Declared::PerArgument,
        stubbing: Stubbing::None,
        summary: "Manages container lifecycle (build, run, stop, pause, unpause, inspect, exec) through a typed \
                  interface for Docker/Podman.",
    },
    NativeTool {
        name: "Canary",
        declared: Declared::PerArgument,
        stubbing: Stubbing::None,
        summary: "Creates and manages named background watchers that monitor long-horizon \
                  operations. An alert or completion wakes the session that created them at once, \
                  with the report as its next input. Host rules measure CPU and GPU temperature, system load, \
                  free memory and free disk. Append ` => tell_owner`, ` => ask_owner`, ` => pause` \
                  or ` => stop` to an alert; the AI is always told. Job actions use the creating \
                  session's normal tool permissions. See the manual section \"Host measurements and actions\".",
    },
    NativeTool {
        name: "Report",
        declared: Declared::Fixed(ToolClass::Write),
        stubbing: Stubbing::None,
        summary: "Reports a named project metric, which the daemon validates and writes to the \
                  session log, the metrics log and the scoreboard. It needs the project's \
                  definition, `.resolute/project.toml`, declaring the metric with this agent \
                  as its reporter; a project made on the Projects page has the file from the \
                  start, with no metrics yet. The manual explains this under \"The project definition\".",
    },
    NativeTool {
        name: "Project",
        declared: Declared::PerArgument,
        stubbing: Stubbing::None,
        summary: "Reads this session's project board and adds to the project's log: a goal, a \
                  card with the checks that make it done, who does a card, a check that passed, \
                  or a note, question, ruling or handoff. A note of kind `drop` takes a goal or card \
                  off the board (a goal takes its cards); the log keeps it, marked dropped, and \
                  is never edited by hand. A goal or card is named by its id (`c4`) or \
                  its exact title; a check by `index` (from 0) or by its exact text in `text`.",
    },
    NativeTool {
        name: FIND_TOOLS,
        declared: Declared::Fixed(ToolClass::Evidence),
        stubbing: Stubbing::None,
        summary: "Finds tools on the connected MCP servers and plugins that are not declared to you yet. \
                  Give words from what the tool should do in `query` (and a server's name in `server` \
                  to search only it); the best matches come back with their server and what they do, \
                  and from the next step on you can call them by name for the rest of the session.",
    },
    NativeTool {
        name: "Schedule",
        declared: Declared::PerArgument,
        stubbing: Stubbing::None,
        summary: "Reads and keeps the calendar: lists events, adds, changes or removes one, and \
                  sets a reminder `reminder_secs` before it. `remind: \"operator\"`, the default, \
                  shows the operator a pop-up and notification and does not wake you; `remind: \
                  \"agent\"` wakes this session when it comes due, with no pop-up, for a follow-up \
                  you set for yourself. A time \
                  (`starts`, `from`, `to`, `at`) is written 2026-10-06T18:30 and read in the \
                  operator's time zone, or in `zone` (a named zone such as Europe/London) when \
                  given; a time with its offset (2026-10-06T18:30:00+01:00, Z for UTC) or zone \
                  (2026-10-06T18:30[America/Denver]) is taken as written. Only an hour a clock \
                  change skips or repeats is refused, naming the choice.",
    },
];

pub const TOTAL_TOOL_SURFACE: usize = 31;

pub fn lookup(name: &str) -> Option<&'static NativeTool> {
    NATIVE.iter().find(|t| t.name == name)
}

pub struct ActionTable {
    pub tool: &'static str,
    pub evidence: &'static [&'static str],
    pub write: &'static [&'static str],
    pub neutral: &'static [&'static str],
}

pub static PER_ARGUMENT: &[ActionTable] = &[
    ActionTable {
        tool: "memory",
        evidence: &["search", "read", "list"],
        write: &["write", "remove", "identity"],
        neutral: &[],
    },
    ActionTable {
        tool: "Git",
        evidence: &["status", "log", "diff", "branch"],
        write: &["add", "commit", "checkout", "merge", "stash", "branch_write"],
        neutral: &[],
    },
    ActionTable {
        tool: "Notebook",
        evidence: &["read"],
        write: &["edit", "execute"],
        neutral: &[],
    },
    ActionTable {
        tool: "Snapshot",
        evidence: &[],
        write: &["restore", "undo"],
        neutral: &["capture", "list", "writes"],
    },
    ActionTable {
        tool: "Orchestrate",
        evidence: &[],
        write: &["build", "run", "exec"],
        neutral: &["stop", "pause", "unpause", "inspect"],
    },
    ActionTable {
        tool: "Canary",
        evidence: &["list", "poll"],
        write: &["create"],
        neutral: &["kill", "update", "clear"],
    },
    ActionTable {
        tool: "Project",
        evidence: &["board", "report", "log"],
        write: &["add", "assign", "check", "note"],
        neutral: &[],
    },
    ActionTable {
        tool: "Schedule",
        evidence: &["list", "get", "between", "day", "next", "reminders"],
        write: &["create", "update", "delete"],
        neutral: &[],
    },
];


pub fn said_for_io(tool: &str, path: &std::path::Path, err: &std::io::Error) -> String {
    if err.raw_os_error().is_none() {
        return format!("{tool}: {}: {err}", path.display());
    }
    match err.raw_os_error() {
        Some(libc::ELOOP) => return format!("{tool}: {} is a symbolic link; name the file it points to, or a path that is not a link.", path.display()),
        Some(libc::ENOTDIR) => return format!("{tool}: a part of {} is not a directory; name a path that exists.", path.display()),
        Some(libc::ENAMETOOLONG) => return format!("{tool}: {} is too long for the filesystem; name a shorter path.", path.display()),
        _ => {}
    }
    match err.kind() {
        std::io::ErrorKind::NotFound if tool == "Read" && path.starts_with("/tmp") => format!("Read: {} was not found in Read's filesystem view. Under namespace confinement Bash /tmp is private to its session and separate from Read/Write/Edit. The agent should hand files between tools through the project folder, or name a path that exists in Read's view.", path.display()),
        std::io::ErrorKind::NotFound => format!("{tool}: {} does not exist; name a path that exists.", path.display()),
        std::io::ErrorKind::PermissionDenied => format!("{tool}: this account may not open {}; the operator grants access to it, so say so and do not retry.", path.display()),
        _ => format!("{tool}: {} could not be used: {err}. If it persists, the operator checks the file and the disk; say so.", path.display()),
    }
}

#[cfg(test)]
mod said_for_io_tests {
    #[test]
    fn does_the_read_guard_explain_private_tmp_without_misdiagnosing_the_host() {
        let missing = std::io::Error::from_raw_os_error(libc::ENOENT);
        let private = super::said_for_io("Read", std::path::Path::new("/tmp/absent"), &missing);
        assert!(private.contains("Bash") && private.contains("private") && private.contains("project"), "{private}");
        let ordinary = super::said_for_io("Read", std::path::Path::new("notes/absent"), &missing);
        assert!(!ordinary.contains("Bash"), "{ordinary}");
        let summary = super::NATIVE.iter().find(|tool| tool.name == "Bash").unwrap().summary;
        for phrase in ["/etc", "/var", "nobody", "sockets", "project", "Read/Write/Edit", "private to the session", "persists across Bash calls and background jobs"] { assert!(summary.contains(phrase), "{summary}"); }
    }

    #[test]
    fn a_link_a_non_directory_and_an_over_long_name_are_the_models_to_repair_and_a_disk_fault_is_the_operators() {
        let path = std::path::Path::new("notes/today.md");
        let link = super::said_for_io("Read", path, &std::io::Error::from_raw_os_error(libc::ELOOP));
        assert!(link.contains("is a symbolic link; name the file it points to"), "{link}");
        let not_dir = super::said_for_io("Read", path, &std::io::Error::from_raw_os_error(libc::ENOTDIR));
        assert!(not_dir.contains("is not a directory; name a path that exists"), "{not_dir}");
        let long = super::said_for_io("Read", path, &std::io::Error::from_raw_os_error(libc::ENAMETOOLONG));
        assert!(long.contains("is too long for the filesystem; name a shorter path"), "{long}");
        for said in [&link, &not_dir, &long] {
            assert!(!said.contains("operator"), "the model's own path was handed to the operator: {said}");
        }
        let disk = super::said_for_io("Read", path, &std::io::Error::from_raw_os_error(libc::EIO));
        assert!(disk.contains("the operator checks the file and the disk"), "{disk}");
    }
}

pub fn stderr_tail(stderr: &str) -> String {
    let mut lines: Vec<&str> = stderr.lines().rev().take(4).collect();
    lines.reverse();
    let tail = lines.join(" ");
    if tail.trim().is_empty() {
        "no message".to_string()
    } else {
        tail
    }
}

pub const EXECUTING_ACTIONS: &[(&str, &str)] = &[("Notebook", "execute")];

pub const EXECUTE_GRANT_CLASS: &str = "execute";

pub fn runs_code(tool: &str, action: Option<&str>) -> bool {
    tool == "Scan" || EXECUTING_ACTIONS
        .iter()
        .any(|(t, a)| *t == tool && action == Some(*a))
}

pub const RUN_SIDE_BY_SIDE: [&str; 7] = ["Read", "Grep", "Glob", "WebSearch", "WebFetch", "Tree", "Diff"];

pub fn runs_side_by_side(tool: &str) -> bool {
    RUN_SIDE_BY_SIDE.contains(&tool)
}

pub fn tool_class_of_command(class: crate::sandbox::classifier::Class) -> ToolClass {
    match class {
        crate::sandbox::classifier::Class::Evidence => ToolClass::Evidence,
        crate::sandbox::classifier::Class::Write => ToolClass::Write,
    }
}

pub fn class_token(class: Option<ToolClass>) -> String {
    class.unwrap_or(ToolClass::Write).as_str().to_string()
}

pub fn grant_class(tool: &str, action: Option<&str>, class: Option<ToolClass>) -> String {
    if runs_code(tool, action) {
        return EXECUTE_GRANT_CLASS.to_string();
    }
    class_token(class)
}

pub fn action_class(tool: &str, action: Option<&str>) -> Option<ToolClass> {
    match lookup(tool)?.declared {
        Declared::Fixed(class) => Some(class),
        Declared::SubClassified => None,
        Declared::PerArgument => {
            let action = action?;
            let table = PER_ARGUMENT.iter().find(|t| t.tool == tool)?;
            if table.evidence.contains(&action) {
                Some(ToolClass::Evidence)
            } else if table.write.contains(&action) {
                Some(ToolClass::Write)
            } else if table.neutral.contains(&action) {
                Some(ToolClass::Neutral)
            } else {
                None
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LayerZero {
    Declared { class: ToolClass, layer: Layer },
    RunPipeline,
    NotNative,
    UnknownAction,
}

pub fn class_in_session(tool: &str, action: Option<&str>, has_agent: bool) -> Option<ToolClass> {
    if tool == "SendMessage" && !has_agent { Some(ToolClass::Write) }
    else { action_class(tool, action) }
}

pub fn layer_zero(tool: &str, action: Option<&str>) -> LayerZero {
    let Some(entry) = lookup(tool) else {
        return LayerZero::NotNative;
    };
    if entry.declared == Declared::SubClassified {
        return LayerZero::RunPipeline;
    }
    match action_class(tool, action) {
        Some(class) => LayerZero::Declared {
            class,
            layer: Layer::Native,
        },
        None => LayerZero::UnknownAction,
    }
}


struct StagedOutput(std::path::PathBuf, std::fs::File, std::path::PathBuf, std::fs::File);
impl StagedOutput {
    fn named_path(&self) -> &std::path::Path { &self.2 }
    fn prepare_staged_output(kind: &str, target: &std::path::Path, root: &std::path::Path) -> std::io::Result<Self> {
        beneath::stage(root, target, kind)
    }
    fn publish(&self, leaf: &std::ffi::OsStr, root: &std::path::Path, target: &std::path::Path) -> std::io::Result<()> {
        beneath::publish_held(&self.1, leaf, root, target)
    }
}
impl Drop for StagedOutput {
    fn drop(&mut self) {
        if let Some(name) = self.2.file_name() { let _ = std::fs::remove_dir_all(beneath::descriptor_path(&self.3).join(name)); }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn staging_cleanup_uses_the_parent_it_held() {
        let root = crate::storage::scratch::root().join(format!("staging-cleanup-{}", crate::session::live::new_id()));
        let project = root.join("project");
        let parent = project.join("output");
        let outside = root.join("outside");
        std::fs::create_dir_all(&parent).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let staging = super::StagedOutput::prepare_staged_output("notebook", &parent.join("answer"), &project).unwrap();
        let foreign = outside.join(staging.named_path().file_name().unwrap());
        std::fs::create_dir(&foreign).unwrap();
        std::fs::write(foreign.join("kept"), b"kept").unwrap();
        std::fs::rename(&parent, project.join("moved")).unwrap();
        std::os::unix::fs::symlink(&outside, &parent).unwrap();
        drop(staging);
        let kept = std::fs::read(foreign.join("kept")).ok();
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(kept.as_deref(), Some(b"kept".as_slice()));
    }

    #[test]
    fn internal_tool_state_ignores_a_linked_project_dot_directory() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("internal-state-link-{}", crate::session::live::new_id()));
        let project = root.join("project");
        let outside = root.join("outside");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink(&outside, project.join(".resolute")).unwrap();
        let layout = crate::storage::Layout::at(root.join("data"));
        crate::storage::tree::ensure(&layout).unwrap();
        let policy = crate::storage::perms::Policy::default();
        let session = crate::session::live::LiveSession::start(&layout, policy, 4096, project.to_str().unwrap(), "test/model", serde_json::Map::new(), None, None, None, None).unwrap();
        let id = session.id();
        let args = |value: serde_json::Value| value.as_object().unwrap().clone();
        crate::tools::todo::run(&layout, id, &args(serde_json::json!({"action":"create", "tasks":[{"content":"local task"}]}))).unwrap();
        crate::memory::tool::run(&layout, project.to_str().unwrap(), id, None, &args(serde_json::json!({"action":"write", "topic":"local", "description":"local memory", "content":"local fact"}))).unwrap();
        std::fs::write(project.join("note.txt"), b"local").unwrap();
        crate::tools::snapshot::run(&layout, id, policy, &args(serde_json::json!({"action":"capture", "name":"local", "scope":"files"})), &project, crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
        let canary = args(serde_json::json!({"action":"create", "name":"local", "target_type":"file", "target":project.join("note.txt").to_str().unwrap(), "interval_sec":5, "metrics":["size_bytes"], "completion_criteria":["file_stalled=3"]}));
        let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            match crate::tools::canary::actions::run(&layout, policy, id, None, crate::tools::canary::actions::By::Model, &canary) {
                Ok(_) => break,
                Err(why) if why.contains("the daemon already has") && std::time::Instant::now() < until => std::thread::sleep(std::time::Duration::from_millis(200)),
                Err(why) => panic!("the canary was not created: {why}"),
            }
        }
        assert!(std::fs::read_dir(&outside).unwrap().next().is_none());
        assert_eq!(std::fs::metadata(&outside).unwrap().permissions().mode() & 0o777, 0o755);
        assert!(layout.session(id).join("todo.json").is_file());
        assert!(crate::memory::project_dir(&layout, project.to_str().unwrap()).is_dir());
        assert!(std::fs::read_dir(layout.canaries()).unwrap().next().is_some());
        drop(session);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn private_staging_follows_no_project_link(kind: &str) {
        let root = crate::storage::scratch::root().join(format!("staging-link-{}", crate::session::live::new_id()));
        let project = root.join("project");
        let outside = root.join("outside");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, project.join("output")).unwrap();
        let result = super::StagedOutput::prepare_staged_output(kind, &project.join("output/answer"), &project);
        let escaped = std::fs::read_dir(&outside).unwrap().next().is_some();
        drop(result);
        std::fs::remove_dir_all(root).unwrap();
        assert!(!escaped, "{kind} created a private work directory outside the project through a link");
    }
    #[test]
    fn notebook_staging_follows_no_project_link() { private_staging_follows_no_project_link("notebook"); }
    #[test]
    fn conversion_staging_follows_no_project_link() { private_staging_follows_no_project_link("conversion"); }

    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn only_evidence_tools_run_side_by_side() {
        for tool in RUN_SIDE_BY_SIDE {
            assert_eq!(
                action_class(tool, None),
                Some(ToolClass::Evidence),
                "`{tool}` runs beside other calls and is not declared evidence"
            );
        }
        for tool in ["Write", "Edit", "Patch", "Bash", "Spawn", "AskUser", "SendMessage", "Todo", "Snapshot"] {
            assert!(!runs_side_by_side(tool), "`{tool}` would run beside other calls");
        }
    }

    #[test]
    fn the_surface_is_these_tools_in_this_order() {
        let names: Vec<&str> = NATIVE.iter().map(|t| t.name).collect();
        assert_eq!(
            names,
            vec![
                "Offer",
                "Bash",
                "Read",
                "Write",
                "Edit",
                "Grep",
                "Glob",
                "WebSearch",
                "WebFetch",
                "AskUser",
                "memory",
                "Spawn",
                "SendMessage",
                "Retrieve",
                "Patch",
                "Tree",
                "Diff",
                "Git",
                "Process",
                "Notebook",
                "CodeExec",
                "Todo",
                "Snapshot",
                "Convert",
                "Scan",
                "Orchestrate",
                "Canary",
                "Report",
                "Project",
                "FindTools",
                "Schedule",
            ],
            "names and the declared order"
        );
    }

    #[test]
    fn the_registry_is_the_full_twenty_seven_tool_surface() {
        assert_eq!(NATIVE.len(), TOTAL_TOOL_SURFACE);
        assert!(lookup("Report").is_some());
    }

    #[test]
    fn no_two_tools_share_a_name() {
        let unique: BTreeSet<&str> = NATIVE.iter().map(|t| t.name).collect();
        assert_eq!(unique.len(), NATIVE.len());
    }

    #[test]
    fn every_tool_declares_its_action_class() {
        for tool in NATIVE {
            match tool.declared {
                Declared::Fixed(_) | Declared::PerArgument => {}
                Declared::SubClassified => assert_eq!(
                    tool.name, "Bash",
                    "Bash is the only tool classified at runtime"
                ),
            }
        }
    }

    #[test]
    fn the_action_classes_are_the_ones_declared() {
        let expect = [
            ("Read", ToolClass::Evidence),
            ("Write", ToolClass::Write),
            ("Edit", ToolClass::Write),
            ("Grep", ToolClass::Evidence),
            ("Glob", ToolClass::Evidence),
            ("WebSearch", ToolClass::Evidence),
            ("WebFetch", ToolClass::Evidence),
            ("AskUser", ToolClass::Neutral),
            ("Spawn", ToolClass::Neutral),
            ("SendMessage", ToolClass::Neutral),
            ("Retrieve", ToolClass::Evidence),
            ("Patch", ToolClass::Write),
            ("Tree", ToolClass::Evidence),
            ("Diff", ToolClass::Evidence),
            ("Process", ToolClass::Neutral),
            ("CodeExec", ToolClass::Write),
            ("Todo", ToolClass::Neutral),
            ("Convert", ToolClass::Write),
            ("Scan", ToolClass::Write),
        ];
        for (name, class) in expect {
            assert_eq!(action_class(name, None), Some(class), "{name}");
        }
    }

    #[test]
    fn git_is_evidence_when_it_reads_and_write_when_it_writes() {
        for command in ["status", "log", "diff", "branch"] {
            assert_eq!(
                action_class("Git", Some(command)),
                Some(ToolClass::Evidence),
                "{command}"
            );
        }
        for command in ["add", "commit", "checkout", "merge", "stash"] {
            assert_eq!(
                action_class("Git", Some(command)),
                Some(ToolClass::Write),
                "{command}"
            );
        }
    }

    #[test]
    fn a_git_command_outside_the_curated_set_is_not_classified() {
        for command in ["push", "reset", "rebase", "clean"] {
            assert_eq!(action_class("Git", Some(command)), None, "{command}");
            assert_eq!(
                layer_zero("Git", Some(command)),
                LayerZero::UnknownAction,
                "{command}"
            );
        }
    }

    #[test]
    fn notebook_execute_is_write_because_running_code_changes_state() {
        assert_eq!(
            action_class("Notebook", Some("read")),
            Some(ToolClass::Evidence)
        );
        assert_eq!(
            action_class("Notebook", Some("edit")),
            Some(ToolClass::Write)
        );
        assert_eq!(
            action_class("Notebook", Some("execute")),
            Some(ToolClass::Write)
        );
    }

    #[test]
    fn snapshot_capture_is_neutral_and_restore_is_a_write() {
        assert_eq!(
            action_class("Snapshot", Some("capture")),
            Some(ToolClass::Neutral)
        );
        assert_eq!(
            action_class("Snapshot", Some("list")),
            Some(ToolClass::Neutral)
        );
        assert_eq!(
            action_class("Snapshot", Some("restore")),
            Some(ToolClass::Write)
        );
    }

    #[test]
    fn orchestrate_types_exec_and_the_other_actions() {
        for action in ["build", "run"] {
            assert_eq!(
                action_class("Orchestrate", Some(action)),
                Some(ToolClass::Write),
                "{action}"
            );
        }
        for action in ["stop", "inspect"] {
            assert_eq!(
                action_class("Orchestrate", Some(action)),
                Some(ToolClass::Neutral),
                "{action}"
            );
        }
        assert_eq!(
            layer_zero("Orchestrate", Some("exec")),
            LayerZero::Declared { class: ToolClass::Write, layer: Layer::Native }
        );
    }

    #[test]
    fn canary_creation_is_a_write_and_watching_is_evidence() {
        assert_eq!(
            action_class("Canary", Some("create")),
            Some(ToolClass::Write)
        );
        for action in ["list", "poll"] {
            assert_eq!(
                action_class("Canary", Some(action)),
                Some(ToolClass::Evidence),
                "{action}"
            );
        }
        for action in ["kill", "clear", "update"] {
            assert_eq!(
                action_class("Canary", Some(action)),
                Some(ToolClass::Neutral),
                "{action}"
            );
        }
    }

    #[test]
    fn every_per_argument_tool_has_an_action_table() {
        for tool in NATIVE
            .iter()
            .filter(|t| t.declared == Declared::PerArgument)
        {
            let table = PER_ARGUMENT
                .iter()
                .find(|t| t.tool == tool.name)
                .unwrap_or_else(|| panic!("no action table for {}", tool.name));
            assert!(
                !(table.evidence.is_empty() && table.write.is_empty() && table.neutral.is_empty()),
                "{} has an empty action table",
                tool.name
            );
        }
    }

    #[test]
    fn no_action_table_names_a_tool_that_is_not_per_argument() {
        for table in PER_ARGUMENT {
            let tool =
                lookup(table.tool).unwrap_or_else(|| panic!("{} is not a native tool", table.tool));
            assert_eq!(
                tool.declared,
                Declared::PerArgument,
                "{} has an action table but is not per-argument",
                table.tool
            );
        }
    }

    #[test]
    fn no_action_is_listed_under_two_classes() {
        for table in PER_ARGUMENT {
            let tool = table.tool;
            for action in table.evidence {
                assert!(!table.write.contains(action), "{tool} {action}");
                assert!(!table.neutral.contains(action), "{tool} {action}");
            }
            for action in table.write {
                assert!(!table.neutral.contains(action), "{tool} {action}");
            }
        }
    }

    #[test]
    fn memory_is_evidence_when_it_reads_and_write_when_it_writes() {
        for action in ["search", "read", "list"] {
            assert_eq!(
                action_class("memory", Some(action)),
                Some(ToolClass::Evidence),
                "{action}"
            );
        }
        for action in ["write", "remove", "identity"] {
            assert_eq!(
                action_class("memory", Some(action)),
                Some(ToolClass::Write),
                "{action}"
            );
        }
    }

    #[test]
    fn memory_without_an_action_is_not_classified_either_way() {
        assert_eq!(action_class("memory", None), None);
        assert_eq!(action_class("memory", Some("purge")), None);
    }

    #[test]
    fn the_stderr_tail_reads_in_the_order_the_program_wrote_it() {
        assert_eq!(
            stderr_tail("one\ntwo\nthree\nfour\nfive\nsix\n"),
            "three four five six"
        );
        assert_eq!(stderr_tail("only\n"), "only");
        assert_eq!(stderr_tail(""), "no message");
        assert_eq!(stderr_tail("   \n  \n"), "no message");
    }

    #[test]
    fn container_exec_is_declared_before_the_command_pipeline() {
        assert!(matches!(layer_zero("Orchestrate", Some("exec")), LayerZero::Declared { class: ToolClass::Write | ToolClass::Neutral, .. }));
        assert_eq!(layer_zero("Bash", None), LayerZero::RunPipeline);
    }

    #[test]
    fn only_bash_falls_through_to_the_pipeline() {
        assert_eq!(layer_zero("Bash", None), LayerZero::RunPipeline);
        assert_eq!(
            layer_zero("Orchestrate", Some("exec")),
            LayerZero::Declared { class: ToolClass::Write, layer: Layer::Native }
        );

        for tool in NATIVE.iter().filter(|t| t.name != "Bash") {
            for action in ["read", "list", "status", "capture", "run", "create", "exec"] {
                assert_ne!(
                    layer_zero(tool.name, Some(action)),
                    LayerZero::RunPipeline,
                    "{} {action} is typed at the tool level",
                    tool.name
                );
            }
        }
    }

    #[test]
    fn layer_zero_reports_itself_as_layer_zero() {
        let verdict = layer_zero("Write", None);
        assert_eq!(
            verdict,
            LayerZero::Declared {
                class: ToolClass::Write,
                layer: Layer::Native,
            }
        );
        assert_eq!(Layer::Native.number(), 0, "before the allowlist");
    }

    #[test]
    fn a_native_write_never_reaches_the_allowlist() {
        let LayerZero::Declared { class, .. } = layer_zero("Write", None) else {
            panic!("Write is declared at the tool level");
        };
        assert_eq!(class, ToolClass::Write);
    }

    #[test]
    fn an_unknown_tool_is_not_this_sections_business() {
        assert_eq!(layer_zero("SomeMcpTool", None), LayerZero::NotNative);
        assert_eq!(action_class("SomeMcpTool", None), None);
        assert!(lookup("SomeMcpTool").is_none());
    }

    #[test]
    fn a_native_tools_class_survives_the_crossing_into_event_vocabulary() {
        assert_eq!(
            crate::taxonomy::base_of_native(ToolClass::Neutral),
            crate::events::ActionClass::Neutral,
            "neutral is the third declared class and must not fold into write"
        );
        assert_eq!(
            crate::taxonomy::base_of_native(ToolClass::Write),
            crate::events::ActionClass::Write
        );
        assert_eq!(
            crate::taxonomy::base_of_native(ToolClass::Evidence),
            crate::events::ActionClass::Evidence
        );
        assert_eq!(
            crate::taxonomy::base_of_command(crate::sandbox::classifier::Class::Write),
            crate::events::ActionClass::Write
        );
        assert_eq!(
            crate::taxonomy::base_of_command(crate::sandbox::classifier::Class::Evidence),
            crate::events::ActionClass::Evidence
        );
    }

    #[test]
    fn the_stubbable_tools_are_the_ones_marked() {
        for name in ["Read", "Grep", "Glob", "WebSearch", "Tree", "Diff"] {
            assert_eq!(
                lookup(name).unwrap().stubbing,
                Stubbing::ByContextManager,
                "{name}"
            );
        }
        assert_eq!(lookup("WebFetch").unwrap().stubbing, Stubbing::AtIngestion);

        for name in [
            "Bash",
            "Write",
            "Edit",
            "AskUser",
            "memory",
            "Spawn",
            "SendMessage",
            "Retrieve",
            "Patch",
            "Git",
            "Process",
            "Notebook",
            "CodeExec",
            "Todo",
            "Snapshot",
            "Convert",
            "Orchestrate",
            "Canary",
        ] {
            assert_eq!(lookup(name).unwrap().stubbing, Stubbing::None, "{name}");
        }
    }

    #[test]
    fn a_write_class_tool_is_never_stubbable() {
        for tool in NATIVE {
            if action_class(tool.name, None) == Some(ToolClass::Write) {
                assert_eq!(tool.stubbing, Stubbing::None, "{}", tool.name);
            }
        }
    }

    #[test]
    fn every_tool_class_survives_the_crossing_into_the_event_log() {
        for class in [ToolClass::Evidence, ToolClass::Write, ToolClass::Neutral] {
            assert_eq!(
                class.as_str(),
                class.as_action_class().as_str(),
                "{class:?}"
            );
        }
    }

    #[test]
    fn every_tool_says_what_it_is_for() {
        for tool in NATIVE {
            assert!(!tool.summary.is_empty(), "{}", tool.name);
        }
    }

    #[test]
    fn the_project_tool_says_how_a_goal_or_card_leaves_the_board() {
        let summary = |name: &str| NATIVE.iter().find(|tool| tool.name == name).map(|tool| tool.summary).unwrap_or_default();
        let project = summary("Project");
        assert!(project.contains("ruling or handoff"), "the control failed: the Project summary no longer lists its note kinds: {project}");
        assert!(
            project.contains("`drop`") && project.contains("off the board") && project.contains("the log keeps it"),
            "the Project summary does not say a `drop` note takes a goal or card off the board and the log keeps it, so an agent deletes the log by hand: {project}"
        );
        let report = summary("Report");
        assert!(
            report.contains(".resolute/project.toml") && report.contains("under \"The project definition\""),
            "the Report summary does not say it needs the project definition and where its fields are shown: {report}"
        );
    }

    #[test]
    fn the_declared_manifests_line_up_with_this_registry() {
        for name in [
            "Read",
            "Grep",
            "Glob",
            "Write",
            "Edit",
            "Bash",
            "WebSearch",
            "WebFetch",
            "Spawn",
        ] {
            assert!(
                crate::sandbox::manifest::native(name).is_some(),
                "permission manifest for {name}"
            );
            assert!(lookup(name).is_some(), "tool registry entry for {name}");
        }
    }
}
