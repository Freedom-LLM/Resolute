use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::tools::budget::{Budgets, Exceeded, Remaining};
use crate::tools::paths::{self, PathError};
use crate::tools::schema::{self, ArgError};
use crate::tools::{LayerZero, ToolClass};

#[derive(Clone, Debug, PartialEq)]
pub struct PreparedCall {
    pub call_id: String,
    pub tool: String,
    pub args: Map<String, Value>,
    pub class: Option<ToolClass>,
    pub resolved_paths: Vec<(String, PathBuf)>,
    pub outside_project: Vec<String>,
    pub budget_remaining: Remaining,
    pub needs_pipeline: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CallError {
    Configuration(String),
    Refusal(String),
    Arguments(ArgError),
    Path {
        arg: String,
        error: PathError,
    },
    Budget(Exceeded),
    Unclassifiable {
        tool: String,
        action: String,
    },
    OperatorsFile {
        arg: String,
        path: String,
    },
    ProjectLog {
        arg: String,
        path: String,
    },
    OperatorsConfig {
        arg: String,
        path: String,
        file: String,
    },
    UncheckedDeclaration {
        arg: String,
        path: String,
        why: String,
    },
}

impl CallError {
    pub fn is_refusal(&self) -> bool {
        match self {
            Self::Refusal(_) | Self::Budget(_) | Self::OperatorsFile { .. } | Self::ProjectLog { .. }
                | Self::OperatorsConfig { .. } | Self::UncheckedDeclaration { .. } => true,
            Self::Path { error: PathError::Escape { .. } | PathError::UnresolvedLink { .. }, .. } => true,
            Self::Configuration(_) | Self::Arguments(_) | Self::Unclassifiable { .. }
                | Self::Path { error: PathError::Empty | PathError::NoHome { .. }, .. } => false,
        }
    }
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CallError::Configuration(reason) | CallError::Refusal(reason) => write!(f, "{reason}"),
            CallError::Arguments(e) => write!(f, "{e}"),
            CallError::Path { arg, error: error @ PathError::Escape { .. } } => write!(f, "argument '{arg}': {error} Native file writes stay inside the project even with a standing grant. Choose a project folder for Write/Edit; a filesystem grant does not move their write root."),
            CallError::Path { arg, error } => write!(f, "argument '{arg}': {error}"),
            CallError::Budget(e) => write!(f, "{}", e.message()),
            CallError::Unclassifiable { tool, action } => write!(
                f,
                "{tool}: no action class is declared for '{action}', so the call cannot be \
                 permitted. This is a gap in how the tool is declared, not something the \
                 operator or the agent can change: use another action, and report it."
            ),
            CallError::OperatorsFile { arg, path } => write!(
                f,
                "argument '{arg}': `{path}` is the operator's own project context file. \
                 The agent has read access to it and no write access. Write what \
                 you want to carry forward to `handoff.md` in the same directory, \
                 which is the agent-authored half of the pair."
            ),
            CallError::ProjectLog { arg, path } => write!(
                f,
                "argument '{arg}': `{path}` is the project's log, and it is written only \
                 through the Project tool: add, assign, check and note. Use that tool; the \
                 record it makes carries who took the action."
            ),
            CallError::OperatorsConfig { arg, path, file } if file == "smart_devices.json" => write!(
                f,
                "argument '{arg}': `{path}` is the operator's `{file}`. It decides whether physical devices ask before acting, so the agent has no write access to it. Ask the operator to change the device security in Settings > Devices."
            ),
            CallError::OperatorsConfig { arg, path, file } if file == MEMORY_STORE || file == crate::memory::identity::FILE => write!(
                f,
                "argument '{arg}': `{path}` is Resolute's {file}, which loads into every \
                 session. Only the memory tool writes it (identity.md also from Settings, \
                 General), and the memory tool asks the operator, so a file tool has no \
                 write access to it. Use the memory tool, or ask the operator."
            ),
            CallError::OperatorsConfig { arg, path, file } => write!(
                f,
                "argument '{arg}': `{path}` is the operator's `{file}`. It decides what \
                 this runtime does, and `hooks.custom` in it names commands that run \
                 with the operator's own access and outside the confinement a tool \
                 process gets, so the agent has no write access to it. Ask the \
                 operator to make the change, or say what you would put in it."
            ),
            CallError::UncheckedDeclaration { arg, path, why } => write!(
                f,
                "argument '{arg}': `{path}` is inside the operator's Resolute home, and \
                 {why}, so whether it is the credential file that configuration names \
                 could not be checked. The agent has no write access there until it can \
                 be: ask the operator to repair that file, or say what you would write."
            ),
        }
    }
}

pub(crate) fn operator_path(path: &Path) -> PathBuf {
    paths::resolve(&path.to_string_lossy(), &std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")), None).unwrap_or_else(|_| path.to_path_buf())
}

pub const MEMORY_STORE: &str = "memory store";

fn the_paths_under(project_root: &Path) -> Result<crate::config::load::Paths, String> {
    match crate::storage::Layout::held_by_this_process() {
        Some(held) => Ok(crate::config::load::Paths::discover_under(held.root(), project_root)),
        None => crate::config::load::Paths::try_discover(None, project_root),
    }
}

fn the_data_folder_holding(path: &Path) -> Result<Option<PathBuf>, String> {
    let root = match crate::storage::Layout::held_by_this_process() {
        Some(held) => held.root().to_path_buf(),
        None => crate::storage::Layout::try_of_this_operator()?.root().to_path_buf(),
    };
    Ok(data_folder_at(path, &root))
}

fn data_folder_at(path: &Path, root: &Path) -> Option<PathBuf> {
    operator_path(path).starts_with(operator_path(root)).then(|| root.to_path_buf())
        .or_else(|| path.ancestors().find(|dir| dir.file_name().is_some_and(|name| name == ".resolute")).map(Path::to_path_buf))
}

fn memory_at(path: &Path, home: &Path) -> Option<String> {
    let at = operator_path(path);
    if at == operator_path(&home.join(crate::memory::identity::FILE)) {
        return Some(crate::memory::identity::FILE.to_string());
    }
    at.starts_with(operator_path(&home.join("memory"))).then(|| MEMORY_STORE.to_string())
}

#[cfg(test)]
pub(crate) fn operators_own_memory(path: &Path) -> Result<Option<String>, String> {
    Ok(the_data_folder_holding(path)?.and_then(|home| memory_at(path, &home)))
}

pub fn operators_own_config(path: &Path) -> Result<Option<String>, String> {
    let home = the_data_folder_holding(path)?;
    if crate::install::tools::managed_write_refusal(&operator_path(path)).is_some() { return Ok(Some("managed tools and trusted startup".into())); }
    let Some(home) = home else { return Ok(None); };
    Ok(operators_own_config_at(path, &home))
}

fn operators_own_config_at(path: &Path, home: &Path) -> Option<String> {
    if operator_path(path).starts_with(operator_path(&home.join("sessions"))) && operator_path(path).file_name().is_some_and(|name| name == "paired_owner") { return Some("paired chat owner".into()); }
    if operator_path(path) == operator_path(&home.join(crate::daemon::platform_pairing::FILE)) { return Some(crate::daemon::platform_pairing::FILE.into()); }
    if operator_path(path) == operator_path(&home.join(format!("{}{}", crate::daemon::platform_pairing::FILE, crate::daemon::platform_pairing::DAMAGED))) { return Some(crate::daemon::platform_pairing::FILE.into()); }
    if operator_path(path) == operator_path(&home.join("smart_devices.json")) { return Some("smart_devices.json".into()); }
    if operator_path(path) == operator_path(&home.join(crate::security::host_key_trust::STORE)) { return Some(crate::security::host_key_trust::STORE.into()); }
    if operator_path(path) == operator_path(&home.join(crate::config::load::CONFIG_FILE)) { return Some(crate::config::load::CONFIG_FILE.into()); }
    if operator_path(&crate::config::secrets_file_for(home)) == operator_path(path) {
        return Some(path.file_name().and_then(|name| name.to_str()).unwrap_or("credential file").into());
    }
    memory_at(path, home)
}

pub fn declaration_it_could_not_check(path: &Path) -> Result<Option<String>, String> {
    Ok(the_data_folder_holding(path)?.and_then(|home| crate::config::load::declared_secrets_file(&home.join(crate::config::load::CONFIG_FILE)).err()))
}

fn declaration_it_could_not_check_for(path: &Path, project_root: &Path) -> Result<Option<String>, String> {
    let paths = the_paths_under(project_root)?;
    let found = [crate::config::value::Layer::User, crate::config::value::Layer::Project]
        .into_iter()
        .filter_map(|layer| Some((paths.dir(layer)?, paths.config(layer)?)))
        .filter(|(dir, _)| operator_path(path).starts_with(operator_path(dir)))
        .find_map(|(_, config)| crate::config::load::declared_secrets_file(&config).err());
    Ok(found.or_else(|| data_folder_at(path, &paths.user_dir).and_then(|home| crate::config::load::declared_secrets_file(&home.join(crate::config::load::CONFIG_FILE)).err())))
}

fn operators_own_config_for(path: &Path, project_root: &Path) -> Result<Option<String>, String> {
    let paths = the_paths_under(project_root)?;
    if operator_path(path).starts_with(operator_path(&paths.user_dir.join("sessions"))) && operator_path(path).file_name().is_some_and(|name| name == "paired_owner") { return Ok(Some("paired chat owner".into())); }
    if operator_path(path) == operator_path(&paths.user_dir.join(crate::daemon::platform_pairing::FILE)) { return Ok(Some(crate::daemon::platform_pairing::FILE.into())); }
    if operator_path(path) == operator_path(&paths.user_dir.join("smart_devices.json")) { return Ok(Some("smart_devices.json".into())); }
    if operator_path(path) == operator_path(&paths.user_dir.join(crate::security::host_key_trust::STORE)) { return Ok(Some(crate::security::host_key_trust::STORE.into())); }
    for layer in [crate::config::value::Layer::User, crate::config::value::Layer::Project] {
        if paths.config(layer).is_some_and(|config| operator_path(&config) == operator_path(path)) { return Ok(Some(crate::config::load::CONFIG_FILE.into())); }
        if paths.secrets(layer).is_some_and(|secrets| operator_path(&secrets) == operator_path(path)) {
            return Ok(Some(path.file_name().and_then(|name| name.to_str()).unwrap_or("credential file").into()));
        }
    }
    Ok(data_folder_at(path, &paths.user_dir).and_then(|home| operators_own_config_at(path, &home)))
}

impl From<ArgError> for CallError {
    fn from(e: ArgError) -> CallError {
        CallError::Arguments(e)
    }
}

pub fn summary_args(tool: &str) -> &'static [&'static str] {
    match tool {
        "Bash" => &["command", "timeout"],
        "CodeExec" => &["code"],
        "Grep" => &["path", "pattern"],
        "Glob" => &["pattern"],
        "WebSearch" => &["query"],
        "WebFetch" => &["url"],
        "AskUser" => &["question"],
        "memory" => &["topic", "query"],
        "Spawn" => &["goal"],
        "SendMessage" => &["recipient"],
        "Retrieve" => &["query"],
        "FindTools" => &["query", "server"],
        "Git" => &["args"],
        "Process" => &["action", "session_id"],
        "Todo" => &["action"],
        "Snapshot" => &["name", "file", "seq"],
        "Orchestrate" => &["volumes", "ports", "image", "command"],
        "Report" => &["metric"],
        "Project" => &["action", "card", "title"],
        "Schedule" => &["action", "title", "starts"],
        "Tree" => &["path"],
        _ => path_args(tool),
    }
}

pub fn path_args(tool: &str) -> &'static [&'static str] {
    match tool {
        "Offer" | "Read" | "Write" | "Edit" | "Patch" | "Notebook" | "Scan" => &["path"],
        "Grep" | "Glob" | "Tree" => &["path"],
        "Diff" => &["source", "target"],
        "Convert" => &["target_path", "source"],
        "Canary" => &["target"],
        _ => &[],
    }
}

pub fn names_something_other_than_a_path(
    tool: &str,
    arg: &str,
    args: &Map<String, Value>,
) -> bool {
    let value = args.get(arg).and_then(Value::as_str).unwrap_or_default();
    is_literal(tool, arg, value, args)
}

fn is_literal(tool: &str, arg: &str, value: &str, args: &Map<String, Value>) -> bool {
    if tool == "Diff" && arg == "target" && value == "git" {
        return true;
    }
    if tool == "Canary" && arg == "target" {
        return matches!(
            args.get("target_type").and_then(Value::as_str),
            Some("process" | "http")
        );
    }
    false
}

pub fn prepare(
    call_id: &str,
    tool: &str,
    raw_args: &Value,
    project_root: &Path,
    home: Option<&Path>,
    budgets: &mut Budgets,
) -> Result<PreparedCall, CallError> {
    build(call_id, tool, raw_args, project_root, home, Some(budgets), None)
}

pub fn prepare_reading_its_own_attachments(
    call_id: &str,
    tool: &str,
    raw_args: &Value,
    project_root: &Path,
    home: Option<&Path>,
    own_attachments: &Path,
    budgets: &mut Budgets,
) -> Result<PreparedCall, CallError> {
    build(call_id, tool, raw_args, project_root, home, Some(budgets), Some(own_attachments))
}

fn reads_its_own_attachment(tool: &str, arg: &str, raw: &str, project_root: &Path, home: Option<&Path>, own_attachments: Option<&Path>) -> Option<PathBuf> {
    let own = own_attachments?;
    if !(matches!(tool, "Read" | "Grep" | "Glob" | "Tree") || tool == "Convert" && arg == "source") { return None; }
    let resolved = paths::resolve(raw, project_root, home).ok()?;
    let own = std::fs::canonicalize(own).ok()?;
    std::fs::canonicalize(&resolved).ok().filter(|held| held.starts_with(&own)).map(|_| resolved)
}

pub fn inspect(
    tool: &str,
    raw_args: &Value,
    project_root: &Path,
    home: Option<&Path>,
) -> Result<PreparedCall, CallError> {
    build("", tool, raw_args, project_root, home, None, None)
}

fn build(
    call_id: &str,
    tool: &str,
    raw_args: &Value,
    project_root: &Path,
    home: Option<&Path>,
    budgets: Option<&mut Budgets>,
    own_attachments: Option<&Path>,
) -> Result<PreparedCall, CallError> {
    if let Some(held) = budgets.as_ref()
        && let Some(reason) = held.tool_refusal(tool)
    {
        return Err(CallError::Configuration(reason));
    }
    let mut args = schema::validate(tool, raw_args)?;

    let action = schema::selected_action(tool, &args);
    let (class, needs_pipeline) = match crate::tools::layer_zero(tool, action.as_deref()) {
        LayerZero::Declared { class, .. } => (Some(class), false),
        LayerZero::RunPipeline => (None, true),
        LayerZero::UnknownAction | LayerZero::NotNative => {
            return Err(CallError::Unclassifiable {
                tool: tool.to_string(),
                action: action.unwrap_or_default(),
            });
        }
    };

    if tool == "Git" && let Some(reason) = paths::git_project_write_refusal(&args, project_root) {
        return Err(CallError::Configuration(reason));
    }

    if tool == "Convert"
        && !args.contains_key("target_path")
        && let Some(source) = args.get("source").and_then(Value::as_str)
        && let Some(format) = args.get("target_format").and_then(Value::as_str)
    {
        let derived = super::convert::target_left_to_the_source(source, &super::convert::target_format_of(format));
        args.insert("target_path".to_string(), Value::String(derived));
    }

    let mut resolved_paths = Vec::new();
    let mut outside_project = Vec::new();
    for arg in path_args(tool) {
        let Some(raw) = args.get(*arg).and_then(Value::as_str) else {
            continue;
        };
        if is_literal(tool, arg, raw, &args) {
            continue;
        }
        let resolved = match paths::normalize(raw, project_root, home) {
            Ok(path) => path,
            Err(paths::PathError::Escape { .. }) if let Some(own) = reads_its_own_attachment(tool, arg, raw, project_root, home, own_attachments) => own,
            Err(paths::PathError::Escape { .. }) if class == Some(ToolClass::Evidence) || tool == "Offer" => {
                outside_project.push(arg.to_string());
                paths::resolve(raw, project_root, home).map_err(|error| CallError::Path {
                    arg: arg.to_string(),
                    error,
                })?
            }
            Err(error) => {
                return Err(CallError::Path {
                    arg: arg.to_string(),
                    error,
                });
            }
        };
        if paths::has_shared_file_name(&resolved) {
            if class == Some(ToolClass::Evidence) || tool == "Offer" {
                if paths::shared_file_reaches_unknown_name(&resolved, project_root) {
                    outside_project.push(arg.to_string());
                }
            } else {
                return Err(CallError::Refusal(format!(
                    "Refused: `{}` shares its file with another name (a hard link), so whether a write would stay inside the project is unknown. Replace it with a file of its own (copy it to a new name, then rename that over it), or change it yourself.",
                    resolved.display()
                )));
            }
        }
        let Some(whole) = resolved.to_str() else {
            return Err(CallError::Configuration(format!(
                "Refused: `{}` is not valid UTF-8, so it cannot be handed to the tool as the path that was checked; the tool would act on a different name. Rename the folder or file to UTF-8, or work on it yourself.",
                resolved.display()
            )));
        };
        args.insert(arg.to_string(), Value::String(whole.to_string()));
        resolved_paths.push((arg.to_string(), resolved));
    }

    if class == Some(ToolClass::Write) {
        for (arg, path) in &resolved_paths {
            let under_resolute = path.parent().is_some_and(|dir| dir.ends_with(".resolute"));
            let is_project_context = path.ends_with("context.md") && under_resolute;
            let is_project_log = under_resolute
                && path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(crate::projects::LOG_FILE));
            if is_project_log {
                return Err(CallError::ProjectLog {
                    arg: arg.clone(),
                    path: path.display().to_string(),
                });
            }
            if is_project_context && !crate::context::agent_may_write(&path.to_string_lossy()) {
                return Err(CallError::OperatorsFile {
                    arg: arg.clone(),
                    path: path.display().to_string(),
                });
            }
            if let Some(why) = crate::install::tools::managed_write_refusal(&operator_path(path)) { return Err(CallError::Refusal(why.into())); }
            if let Some(named) = operators_own_config_for(path, project_root).map_err(CallError::Configuration)? {
                return Err(CallError::OperatorsConfig {
                    arg: arg.clone(),
                    path: path.display().to_string(),
                    file: named,
                });
            }
            if let Some(why) = declaration_it_could_not_check_for(path, project_root).map_err(CallError::Configuration)? {
                return Err(CallError::UncheckedDeclaration {
                    arg: arg.clone(),
                    path: path.display().to_string(),
                    why,
                });
            }
        }
    }

    let budget_remaining = match budgets {
        Some(budgets) => budgets.admit(tool).map_err(CallError::Budget)?,
        None => Remaining::default(),
    };

    Ok(PreparedCall {
        call_id: call_id.to_string(),
        tool: tool.to_string(),
        args,
        class,
        resolved_paths,
        outside_project,
        budget_remaining,
        needs_pipeline,
    })
}

impl PreparedCall {
    pub fn prompts_without_grant(&self) -> Option<bool> {
        self.class
            .map(|c| c != ToolClass::Evidence || !self.outside_project.is_empty())
    }

    pub fn manifest(&self) -> Option<crate::sandbox::manifest::Permissions> {
        crate::sandbox::manifest::native(&self.tool)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    struct Project {
        dir: PathBuf,
    }

    impl Project {
        fn new(tag: &str) -> Project {
            let dir = crate::storage::scratch::root()
                .join(format!("resolute-call-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("src")).expect("tree");
            fs::write(dir.join("src/main.rs"), "fn main() {}").expect("file");
            Project { dir }
        }

        fn root(&self) -> PathBuf {
            self.dir.canonicalize().expect("canonical")
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn prepare_in(
        project: &Project,
        tool: &str,
        args: Value,
        budgets: &mut Budgets,
    ) -> Result<PreparedCall, CallError> {
        prepare("call-1", tool, &args, &project.root(), None, budgets)
    }

    fn ok(project: &Project, tool: &str, args: Value) -> PreparedCall {
        let mut budgets = Budgets::new();
        prepare_in(project, tool, args, &mut budgets).unwrap_or_else(|e| panic!("{tool}: {e}"))
    }

    #[test]
    fn a_path_under_a_folder_whose_name_is_not_utf8_is_refused_rather_than_respelled() {
        use std::os::unix::ffi::OsStrExt;
        let base = crate::storage::scratch::root().join(format!("resolute-call-latin1-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let project = base.join(std::ffi::OsStr::from_bytes(b"caf\xe9"));
        fs::create_dir_all(project.join("src")).unwrap();
        fs::write(project.join("src/main.rs"), "fn main() {}").unwrap();
        let mut budgets = Budgets::new();
        let refused = prepare("call-1", "Read", &json!({"path": "src/main.rs"}), &project.canonicalize().unwrap(), None, &mut budgets);
        let _ = fs::remove_dir_all(&base);
        let Err(CallError::Configuration(why)) = refused else { panic!("a non-UTF-8 path was handed on: {refused:?}") };
        assert!(why.contains("UTF-8"), "{why}");
        let p = Project::new("utf8-control");
        ok(&p, "Read", json!({"path": "src/main.rs"}));
    }

    #[test]
    fn an_unknown_tool_stops_before_anything_else() {
        let p = Project::new("unknown");
        let mut budgets = Budgets::new();
        let err = prepare_in(&p, "NoSuchTool", json!({}), &mut budgets).unwrap_err();
        assert!(
            matches!(err, CallError::Arguments(ArgError::UnknownTool(_))),
            "{err:?}"
        );
        assert_eq!(budgets.turn_used(), 0, "and it cost nothing");
    }

    #[test]
    fn a_bad_argument_is_refused_before_the_path_is_touched() {
        let p = Project::new("badarg");
        let mut budgets = Budgets::new();
        let err = prepare_in(
            &p,
            "Read",
            json!({"path": "../../etc/passwd", "limit": "lots"}),
            &mut budgets,
        )
        .unwrap_err();
        assert!(
            matches!(err, CallError::Arguments(ArgError::WrongType { .. })),
            "{err:?}"
        );
    }

    #[test]
    fn a_refused_call_never_spends_the_budget() {
        let p = Project::new("nospend");
        let mut budgets = Budgets::new();
        for args in [json!({}), json!({"path": "a", "limit": 99_999})] {
            let _ = prepare_in(&p, "Read", args, &mut budgets);
        }
        let _ = prepare_in(
            &p,
            "Write",
            json!({"path": "../../etc/passwd", "content": "x"}),
            &mut budgets,
        );
        assert_eq!(budgets.session_used("Read"), 0);
        assert_eq!(budgets.session_used("Write"), 0);
        assert_eq!(budgets.turn_used(), 0);
    }

    #[test]
    fn a_read_outside_the_project_is_a_permission_question_and_a_write_is_not() {
        let p = Project::new("outside");
        let mut budgets = Budgets::new();

        let read = prepare_in(&p, "Read", json!({"path": "/etc/hostname"}), &mut budgets)
            .expect("a read outside the project reaches the grant order");
        assert_eq!(read.outside_project, vec!["path".to_string()]);
        assert_eq!(read.class, Some(ToolClass::Evidence));
        assert_eq!(read.prompts_without_grant(), Some(true));

        let inside = ok(&p, "Read", json!({"path": "a.txt"}));
        assert!(inside.outside_project.is_empty());
        assert_eq!(inside.prompts_without_grant(), Some(false));

        let write = prepare_in(
            &p,
            "Write",
            json!({"path": "/etc/hostname", "content": "x"}),
            &mut budgets,
        )
        .unwrap_err();
        assert!(
            matches!(
                write,
                CallError::Path {
                    error: PathError::Escape { .. },
                    ..
                }
            ),
            "{write:?}"
        );
    }

    #[test]
    fn a_successful_call_spends_exactly_one() {
        let p = Project::new("spend");
        let mut budgets = Budgets::from_config(&crate::config::from_str_for_test(
            "max_tool_calls_per_turn = 20\n[tool_budgets]\nRead = 500\n",
        ));
        let call =
            prepare_in(&p, "Read", json!({"path": "src/main.rs"}), &mut budgets).expect("prepared");
        assert_eq!(budgets.session_used("Read"), 1);
        assert_eq!(call.budget_remaining.session, 499);
        assert_eq!(call.budget_remaining.turn, 19);
    }

    #[test]
    fn a_spent_budget_refuses_the_call() {
        let p = Project::new("spent");
        let mut budgets = Budgets::from_config(&crate::config::from_str_for_test("[tool_budgets]\nSpawn = 20\n"));
        for _ in 0..20 {
            prepare_in(&p, "Spawn", json!({"goal": "x"}), &mut budgets).expect("within budget");
        }
        let err = prepare_in(&p, "Spawn", json!({"goal": "x"}), &mut budgets).unwrap_err();
        assert!(matches!(err, CallError::Budget(_)), "{err:?}");
    }

    #[test]
    fn a_path_argument_is_resolved_in_place() {
        let p = Project::new("resolve");
        let call = ok(&p, "Read", json!({"path": "./src/../src/main.rs"}));
        let want = p.root().join("src/main.rs");
        assert_eq!(call.args["path"], json!(want.display().to_string()));
        assert_eq!(call.resolved_paths, vec![("path".to_string(), want)]);
    }

    #[test]
    fn a_path_that_escapes_the_project_is_refused() {
        let p = Project::new("escape");
        let mut budgets = Budgets::new();
        let err = prepare_in(
            &p,
            "Write",
            json!({"path": "../evil", "content": "x"}),
            &mut budgets,
        )
        .unwrap_err();
        match err {
            CallError::Path { arg, .. } => assert_eq!(arg, "path"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_agent_cannot_write_the_operators_project_context_file() {
        let p = Project::new("ctxwrite");
        fs::create_dir_all(p.root().join(".resolute")).expect("dir");
        let mut budgets = Budgets::new();
        for (tool, args) in [
            (
                "Write",
                json!({"path": ".resolute/context.md", "content": "mine now"}),
            ),
            (
                "Edit",
                json!({"path": "./.resolute/context.md", "old_string": "a", "new_string": "b"}),
            ),
            (
                "Write",
                json!({"path": "src/../.resolute/context.md", "content": "x"}),
            ),
        ] {
            let err = prepare_in(&p, tool, args, &mut budgets).unwrap_err();
            match err {
                CallError::OperatorsFile { arg, .. } => assert_eq!(arg, "path", "{tool}"),
                other => panic!("{tool}: {other:?}"),
            }
            assert!(
                CallError::OperatorsFile {
                    arg: "path".into(),
                    path: "x".into()
                }
                .to_string()
                .contains("handoff.md"),
                "the refusal does not name the file the agent is meant to use"
            );
        }
    }

    #[test]
    fn device_security_is_operator_owned_in_default_and_custom_data_roots() {
        if std::env::var_os("RESOLUTE_DEVICE_RECORD_GATE").is_none() {
            let p = Project::new("device-security");
            for name in [".resolute", "custom-data"] {
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "tools::call::tests::device_security_is_operator_owned_in_default_and_custom_data_roots", "--nocapture"])
                    .env("RESOLUTE_DEVICE_RECORD_GATE", p.root())
                    .env("RESOLUTE_HOME", p.root().join(name))
                    .output().unwrap();
                assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            }
            return;
        }
        let root = PathBuf::from(std::env::var_os("RESOLUTE_DEVICE_RECORD_GATE").unwrap());
        let home = PathBuf::from(std::env::var_os("RESOLUTE_HOME").unwrap());
        fs::create_dir_all(&home).unwrap();
        for file in ["config.toml", "smart_devices.json", crate::daemon::platform_pairing::FILE, "sessions/session/paired_owner", crate::security::host_key_trust::STORE] {
            let path = home.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let original = if file == "config.toml" { "" } else { r#"{"devices":[{"name":"lock","security":"high"}]}"# };
            fs::write(&path, original).unwrap();
            for (tool, args) in [
                ("Write", json!({"path": path, "content": "changed"})),
                ("Edit", json!({"path": path, "old_string": "high", "new_string": "low"})),
                ("Patch", json!({"path": path, "patch": "@@ -1 +1 @@\n-high\n+low\n"})),
            ] {
                let result = inspect(tool, &args, &root, None);
                assert!(matches!(result, Err(CallError::OperatorsConfig { .. })), "{tool} to {path:?}: {result:?}");
                assert_eq!(fs::read_to_string(&path).unwrap(), original);
            }
            if file == crate::security::host_key_trust::STORE {
                assert_eq!(operators_own_config(&path).unwrap().as_deref(), Some(file), "the SSH host-key store is not the operator's own file in the data folder");
            }
            if file == "smart_devices.json" {
                assert_eq!(operators_own_config(&path).unwrap().as_deref(), Some(file));
                let err = inspect("Write", &json!({"path": path, "content": "low"}), &root, None).unwrap_err();
                assert!(err.to_string().contains("Settings > Devices"));
            }
        }
        assert!(inspect("Write", &json!({"path": root.join("smart_devices.json"), "content": "project data"}), &root, None).is_ok());
    }

    #[test]
    fn a_convert_with_no_target_is_checked_against_the_file_it_would_write() {
        let p = Project::new("convertderived");
        let dir = p.root().join(".resolute");
        fs::create_dir_all(&dir).expect("dir");
        fs::write(dir.join("config.json"), "{\"sandbox\": false}").expect("file");
        let named = prepare_in(
            &p,
            "Convert",
            json!({"source": ".resolute/config.json", "target_format": "toml", "target_path": ".resolute/config.toml"}),
            &mut Budgets::new(),
        )
        .err();
        assert!(matches!(named, Some(CallError::OperatorsConfig { .. })), "the control: a Convert naming the operator's config as its target was not refused: {named:?}");
        let derived = prepare_in(
            &p,
            "Convert",
            json!({"source": ".resolute/config.json", "target_format": " .TOML "}),
            &mut Budgets::new(),
        )
        .err();
        assert!(
            matches!(derived, Some(CallError::OperatorsConfig { .. })),
            "a Convert that left its target to be derived from its source wrote the operator's config unchecked: {derived:?}"
        );
    }

    #[test]
    fn a_secrets_declaration_that_cannot_be_checked_does_not_leave_its_file_writable() {
        use std::os::unix::fs::PermissionsExt;
        let p = Project::new("unchecked");
        let dir = p.root().join(".resolute");
        let config = dir.join("config.toml");
        fs::create_dir_all(&dir).expect("dir");
        fs::write(&config, "secrets_file = \"keys.toml\"\n").expect("file");
        let write = || {
            prepare_in(
                &p,
                "Write",
                json!({"path": ".resolute/keys.toml", "content": "key = \"x\""}),
                &mut Budgets::new(),
            )
            .err()
        };
        let control = write();
        assert!(
            matches!(control, Some(CallError::OperatorsConfig { .. })),
            "the control failed: {control:?}"
        );

        fs::write(&config, "secrets_file = \"keys.toml\"\n[broken\n").expect("file");
        let unparsed = write();
        assert!(
            matches!(&unparsed, Some(e @ CallError::UncheckedDeclaration { .. }) if e.to_string().contains(&config.display().to_string())),
            "a write to the declared credential file went ahead while its declaration could not be parsed: {unparsed:?}"
        );

        fs::write(&config, "secrets_file = \"keys.toml\"\n").expect("file");
        fs::set_permissions(&config, fs::Permissions::from_mode(0o000)).expect("mode");
        let readable_anyway = fs::read_to_string(&config).is_ok();
        let unread = write();
        fs::set_permissions(&config, fs::Permissions::from_mode(0o644)).expect("mode");
        if readable_anyway {
            crate::enforcement::stood_down(
                "a configuration this account may not read",
                Some("this account read a mode-000 file, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        assert!(
            matches!(&unread, Some(e @ CallError::UncheckedDeclaration { .. }) if e.to_string().contains(&config.display().to_string())),
            "a write to the declared credential file went ahead while its declaration could not be read: {unread:?}"
        );
    }

    #[test]
    fn the_handoff_and_ordinary_files_are_untouched_by_that_rule() {
        let p = Project::new("ctxcontrol");
        fs::create_dir_all(p.root().join(".resolute")).expect("dir");
        fs::write(p.root().join(".resolute/context.md"), "standing knowledge").expect("file");

        ok(
            &p,
            "Write",
            json!({"path": ".resolute/handoff.md", "content": "left off here"}),
        );
        ok(&p, "Read", json!({"path": ".resolute/context.md"}));
        ok(
            &p,
            "Write",
            json!({"path": "docs/context.md", "content": "not the operator's"}),
        );
    }

    #[test]
    fn both_of_diffs_path_arguments_are_resolved() {
        let p = Project::new("diff");
        fs::write(p.root().join("src/other.rs"), "").expect("file");
        let call = ok(
            &p,
            "Diff",
            json!({"source": "src/main.rs", "target": "src/other.rs"}),
        );
        assert_eq!(call.resolved_paths.len(), 2);
    }

    #[test]
    fn diffs_git_target_is_left_alone() {
        let p = Project::new("diffgit");
        let call = ok(
            &p,
            "Diff",
            json!({"source": "src/main.rs", "target": "git"}),
        );
        assert_eq!(call.args["target"], json!("git"));
        assert_eq!(call.resolved_paths.len(), 1, "only source is a path");
    }

    #[test]
    fn an_argument_that_is_not_a_path_is_not_normalized() {
        let p = Project::new("convert");
        let call = ok(
            &p,
            "Convert",
            json!({"source": "src/main.rs", "target_format": "html"}),
        );
        assert_eq!(call.args["target_format"], json!("html"));
        let resolved: Vec<&str> = call
            .resolved_paths
            .iter()
            .map(|(a, _)| a.as_str())
            .collect();
        assert_eq!(resolved, vec!["target_path", "source"], "the file Convert would write was not resolved beside its source");
        assert!(call.args["target_path"].as_str().is_some_and(|path| path.ends_with("src/main.html")), "{}", call.args["target_path"]);
    }

    #[test]
    fn the_daemon_proxied_tools_do_not_have_their_paths_forced_into_the_project() {
        let p = Project::new("proxied");
        for (tool, args) in [
            ("memory", json!({"action": "read", "topic": "t"})),
            ("Retrieve", json!({"seq": 3})),
            ("Todo", json!({"action": "read"})),
            ("Canary", json!({"action": "list"})),
        ] {
            let call = ok(&p, tool, args);
            assert!(call.resolved_paths.is_empty(), "{tool}");
        }
    }

    #[test]
    fn a_fixed_class_tool_is_classified_from_its_declaration() {
        let p = Project::new("fixed");
        let call = ok(&p, "Write", json!({"path": "new.txt", "content": "x"}));
        assert_eq!(call.class, Some(ToolClass::Write));
        assert!(!call.needs_pipeline);
        assert_eq!(call.prompts_without_grant(), Some(true));
    }

    #[test]
    fn a_per_argument_tool_is_classified_from_the_argument() {
        let p = Project::new("perarg");
        assert_eq!(
            ok(&p, "Git", json!({"command": "status"})).class,
            Some(ToolClass::Evidence)
        );
        assert_eq!(
            ok(&p, "Git", json!({"command": "commit"})).class,
            Some(ToolClass::Write)
        );
    }

    #[test]
    fn an_evidence_call_does_not_prompt_and_a_neutral_one_does() {
        let p = Project::new("prompting");
        assert_eq!(
            ok(&p, "Read", json!({"path": "src/main.rs"})).prompts_without_grant(),
            Some(false)
        );
        assert_eq!(
            ok(&p, "AskUser", json!({"question": "?"})).prompts_without_grant(),
            Some(true),
            "neutral prompts too"
        );
    }

    #[test]
    fn bash_arrives_unclassified_and_says_so() {
        let p = Project::new("bash");
        let call = ok(&p, "Bash", json!({"command": "ls -la"}));
        assert_eq!(call.class, None);
        assert!(call.needs_pipeline);
        assert_eq!(call.prompts_without_grant(), None);
    }

    #[test]
    fn orchestrate_exec_and_run_are_declared_writes_before_the_pipeline() {
        let p = Project::new("orchestrate");
        let call = ok(
            &p,
            "Orchestrate",
            json!({"action": "exec", "command": "ls"}),
        );
        assert!(!call.needs_pipeline);
        assert_eq!(call.class, Some(ToolClass::Write));

        let call = ok(
            &p,
            "Orchestrate",
            json!({"action": "run", "image": "alpine"}),
        );
        assert!(!call.needs_pipeline);
        assert_eq!(call.class, Some(ToolClass::Write));
    }

    #[test]
    fn classification_sees_the_resolved_path_not_the_typed_one() {
        let p = Project::new("order");
        let call = ok(
            &p,
            "Write",
            json!({"path": "./src/./main.rs", "content": "x"}),
        );
        assert_eq!(call.class, Some(ToolClass::Write));
        assert_eq!(
            call.resolved_paths[0].1,
            p.root().join("src/main.rs"),
            "resolved before the class was assigned"
        );
    }

    #[test]
    fn a_prepared_call_carries_its_built_in_manifest() {
        let p = Project::new("manifest");
        let call = ok(&p, "Read", json!({"path": "src/main.rs"}));
        let manifest = call.manifest().expect("a built-in manifest");
        assert!(manifest.filesystem.write.is_empty(), "Read writes nothing");
        assert!(!manifest.exec.can_exec);
    }

    #[test]
    fn every_native_tool_has_a_manifest_to_carry() {
        for tool in crate::tools::NATIVE {
            assert!(
                crate::sandbox::manifest::native(tool.name).is_some(),
                "no built-in manifest for {}",
                tool.name
            );
        }
    }

    #[test]
    fn defaults_are_filled_in_by_the_time_the_call_is_prepared() {
        let p = Project::new("defaults");
        let call = ok(&p, "Read", json!({"path": "src/main.rs"}));
        assert_eq!(call.args["limit"], json!(500));
        assert_eq!(call.args["offset"], json!(1));
    }

    #[test]
    fn the_call_id_survives_so_the_result_can_be_correlated() {
        let p = Project::new("callid");
        let mut budgets = Budgets::new();
        let call = prepare(
            "abc-123",
            "Read",
            &json!({"path": "src/main.rs"}),
            &p.root(),
            None,
            &mut budgets,
        )
        .expect("prepared");
        assert_eq!(call.call_id, "abc-123");
        assert_eq!(call.tool, "Read");
    }

    #[test]
    fn every_refusal_is_a_sentence_the_agent_can_retry_from() {
        let p = Project::new("messages");
        let mut budgets = Budgets::new();
        for args in [
            json!({}),
            json!({"path": "a", "limit": 99_999}),
            json!({"path": "a", "nonsense": 1}),
        ] {
            let err = prepare_in(&p, "Read", args, &mut budgets).unwrap_err();
            let message = err.to_string();
            assert!(!message.is_empty());
            assert!(
                message.contains("Read") || message.contains("path"),
                "{message}"
            );
        }
        let err = prepare_in(
            &p,
            "Write",
            json!({"path": "../../etc/passwd", "content": "x"}),
            &mut budgets,
        )
        .unwrap_err();
        assert!(err.to_string().contains("outside the project"), "{err}");
    }
}

#[cfg(test)]
mod operator_config_tests {
    use super::*;

    #[test]
    fn a_home_lookup_that_fails_after_start_refuses_the_call_without_panicking() {
        let layout = crate::storage::Layout::try_of_this_operator().unwrap();
        let target = layout.root().join("smart_devices.json");
        assert!(format!("{:?}", operators_own_config(&target)).contains("smart_devices.json"));
        let why = "Account lookup unavailable. The operator sets HOME or repairs getent before retrying.";
        let result = crate::storage::with_operator_lookup_failure(why, || {
            std::panic::catch_unwind(|| operators_own_config(&target))
        });
        let refusal = result.expect("a running daemon's tool call panicked after account lookup failed");
        assert!(format!("{refusal:?}").contains(why), "{refusal:?}");
        assert!(format!("{:?}", operators_own_config(&target)).contains("smart_devices.json"));
    }


    fn refusal(path: &std::path::Path) -> Option<String> {
        let named = operators_own_config(path).unwrap()?;
        Some(
            CallError::OperatorsConfig {
                arg: "path".to_string(),
                path: path.display().to_string(),
                file: named,
            }
            .to_string(),
        )
    }

    #[test]
    fn identity_md_and_the_memory_store_are_the_operators_to_write_like_the_configuration() {
        let home = std::path::Path::new("/home/op/.resolute");
        for path in [home.join(crate::memory::identity::FILE), home.join("memory").join(crate::memory::SHARED_PARTITION).join(crate::memory::INDEX_FILE), home.join("memory/home-op-work/notes.md")] {
            let said = refusal(&path).unwrap_or_else(|| panic!("a native write to {} is not refused", path.display()));
            assert!(said.contains("memory tool") || said.contains("identity.md"), "the refusal does not say what writes it: {said}");
        }
        for path in [home.join("sessions/s_1/notes.md"), std::path::PathBuf::from("/home/op/work/identity.md"), std::path::PathBuf::from("/home/op/work/memory/notes.md")] {
            assert_eq!(refusal(&path), None, "the control failed: {} is refused", path.display());
        }
    }

    #[test]
    fn the_configuration_a_hook_is_declared_in_is_the_operators_to_write() {
        for named in ["config.toml", "secrets.toml"] {
            let path = std::path::Path::new("/w/project/.resolute").join(named);
            let said = refusal(&path)
                .unwrap_or_else(|| panic!("a write to {named} beside the project is not refused"));
            assert!(said.contains(named), "the refusal does not name it: {said}");
            assert!(
                said.contains("hooks.custom"),
                "the refusal does not say what is at stake: {said}"
            );
            assert!(
                said.contains("Ask the operator"),
                "the refusal does not say what to do instead: {said}"
            );
        }
    }

    #[test]
    fn a_file_the_agent_owns_beside_it_is_still_writable() {
        for path in [
            "/w/project/.resolute/handoff.md",
            "/w/project/config.toml",
            "/w/project/src/config.toml",
        ] {
            assert!(
                refusal(std::path::Path::new(path)).is_none(),
                "{path} is refused, so the guard reaches past the operator's own file"
            );
        }
    }
}

#[cfg(test)]
mod a_later_native_lookup_refuses_config_classification {
    #[test]
    fn a_home_lookup_failure_in_native_preparation_is_refused_without_panicking() {
        let root = crate::storage::scratch::root().join(format!("native-home-lookup-{}", crate::session::live::new_id()));
        let path = root.join("smart_devices.json");
        crate::storage::with_operator_lookup(Ok(crate::storage::Layout::at(&root)), || {
            let control = super::operators_own_config_for(&path, &root);
            assert!(format!("{control:?}").contains("smart_devices.json"), "the known-root control was not protected");
            let why = "Account lookup unavailable. The operator sets HOME or repairs getent before retrying.";
            let refused = crate::storage::with_operator_lookup_failure(why, || {
                std::panic::catch_unwind(|| super::operators_own_config_for(&path, &root))
            });
            let refused = refused.expect("native preparation unwound when a late account lookup failed");
            let said = format!("{refused:?}");
            assert!(said.starts_with("Err(") && said.contains(why), "native preparation did not carry the lookup refusal: {said}");
            let recovered = super::operators_own_config_for(&path, &root);
            assert!(format!("{recovered:?}").contains("smart_devices.json"), "the lookup injection did not restore its known-root control");
        });
    }
}

#[cfg(test)]
mod a_held_root_does_not_repeat_the_account_lookup {
    #[test]
    fn a_home_lookup_failure_keeps_a_held_roots_credential_protection() {
        let root = crate::storage::scratch::root().join(format!("native-held-control-{}", crate::session::live::new_id()));
        let _held = crate::storage::Layout::hold_for_this_thread(&root);
        let path = root.join("smart_devices.json");
        let why = "Account lookup unavailable. The operator sets HOME or repairs getent before retrying.";
        let protected = crate::storage::with_operator_lookup_failure(why, || std::panic::catch_unwind(|| super::operators_own_config(&path)));
        let protected = protected.expect("the held-root classifier repeated an account lookup");
        assert!(format!("{protected:?}").contains("smart_devices.json"));
        let project = root.with_extension("project");
        for (file, expected) in [(crate::memory::identity::FILE, crate::memory::identity::FILE), ("memory/MEMORY.md", super::MEMORY_STORE)] {
            let path = project.join(".resolute").join(file);
            let protected = crate::storage::with_operator_lookup_failure(why, || std::panic::catch_unwind(|| super::operators_own_config_for(&path, &project)));
            let protected = protected.expect("the conventional private-store classifier repeated an account lookup");
            assert!(format!("{protected:?}").contains(expected), "the conventional private store lost protection: {protected:?}");
        }
        let outside = root.with_extension("outside").join("ordinary.txt");
        let unprotected = crate::storage::with_operator_lookup_failure(why, || std::panic::catch_unwind(|| super::operators_own_memory(&outside).unwrap()));
        assert_eq!(format!("{:?}", unprotected.expect("the held-root memory classifier repeated an account lookup")), "None");
    }
}
