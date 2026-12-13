pub mod display_redaction;
pub mod flags;
pub mod agent;
pub mod audit_cmd;
pub mod automations_cmd;
pub mod backup_cmd;
pub mod bundle_cmd;

pub mod cabinet_cmd;
pub mod canary_cmd;
pub mod catalog_cmd;
pub mod client;
pub mod config_cmd;
pub mod contribution_cmd;
pub mod dashboard_cmd;
pub mod devices_cmd;
pub mod doctor;
pub mod grants_cmd;
pub mod help_cmd;
pub mod manual_cmd;
pub mod hooks_cmd;
pub mod interrupt;
pub mod mcp_cmd;
pub mod operator_act;
pub mod models;
pub mod package_cmd;
pub mod plugins_cmd;
pub mod prompt_cmd;
pub mod promptdrawer;
pub mod quiet;
pub mod providers;
pub mod run;
pub mod secret;
pub mod session;
pub mod sessions_cmd;
pub mod settings;
pub mod slash;
pub mod team_cmd;
pub mod ui;
pub mod usage_cmd;
pub mod version_cmd;

pub fn a_reader_that_stops_reading_ends_the_command_quietly() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let said = info
            .payload()
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| info.payload().downcast_ref::<&str>().copied())
            .unwrap_or_default();
        if said.starts_with("failed printing to stdout") && said.contains("Broken pipe") {
            std::process::exit(i32::from(Exit::General.code()));
        }
        previous(info);
    }));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Exit {
    Success = 0,
    General = 1,
    PermissionDenied = 2,
    Config = 3,
    Network = 4,
    NotFound = 5,
    Sandbox = 6,
    BudgetExceeded = 7,
    CleanupNeeded = 8,
}

impl Exit {
    pub fn code(self) -> u8 {
        self as u8
    }

    pub fn meaning(self) -> &'static str {
        match self {
            Exit::Success => "Success",
            Exit::General => "General error",
            Exit::PermissionDenied => "Permission denied (operator or system)",
            Exit::Config => "Config error (parse, validation, missing)",
            Exit::Network => "Network error (unreachable backend, timeout)",
            Exit::NotFound => "Not found (session, model, agent, skill)",
            Exit::Sandbox => "Sandbox error (namespace, seccomp failure)",
            Exit::BudgetExceeded => "Budget exceeded",
            Exit::CleanupNeeded => {
                "Cleanup needed (stale sessions, corrupted index, orphaned namespaces)"
            }
        }
    }
}

impl From<Exit> for std::process::ExitCode {
    fn from(exit: Exit) -> std::process::ExitCode {
        std::process::ExitCode::from(exit.code())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub message: String,
    pub exit: Exit,
}

impl Failure {
    pub fn not_found(message: impl Into<String>) -> Failure {
        Failure {
            message: message.into(),
            exit: Exit::NotFound,
        }
    }

    pub fn permission_denied(message: impl Into<String>) -> Failure {
        Failure {
            message: message.into(),
            exit: Exit::PermissionDenied,
        }
    }

    pub fn general(message: impl Into<String>) -> Failure {
        Failure {
            message: message.into(),
            exit: Exit::General,
        }
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Failure {
        Failure::general(message)
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

pub static EXIT_CODES: &[Exit] = &[
    Exit::Success,
    Exit::General,
    Exit::PermissionDenied,
    Exit::Config,
    Exit::Network,
    Exit::NotFound,
    Exit::Sandbox,
    Exit::BudgetExceeded,
    Exit::CleanupNeeded,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Group {
    pub name: &'static str,
    pub commands: &'static [&'static str],
    pub in_session: &'static [&'static str],
}

pub static GROUPS: &[Group] = &[
    Group {
        name: "Session",
        commands: &["run", "attach", "resume", "sessions", "log", "kill", "end"],
        in_session: &["/end", "/clear"],
    },
    Group {
        name: "Model",
        commands: &["models"],
        in_session: &["/model", "/model-config"],
    },
    Group {
        name: "Config",
        commands: &["config"],
        in_session: &["/web-config"],
    },
    Group {
        name: "Skills",
        commands: &["skills"],
        in_session: &["/skills"],
    },
    Group {
        name: "Memory",
        commands: &["memory"],
        in_session: &["/memory"],
    },
    Group {
        name: "Context",
        commands: &[],
        in_session: &["/context"],
    },
    Group {
        name: "Mode",
        commands: &["mode"],
        in_session: &["/mode", "/plan", "/unlock", "/rebel", "/rebel-config"],
    },
    Group {
        name: "Agent",
        commands: &["agent"],
        in_session: &["/agent"],
    },
    Group {
        name: "Team",
        commands: &["team"],
        in_session: &[],
    },
    Group {
        name: "Task",
        commands: &["task"],
        in_session: &[],
    },
    Group {
        name: "Project",
        commands: &["project"],
        in_session: &[],
    },
    Group {
        name: "Scoreboard",
        commands: &["scoreboard"],
        in_session: &["/scoreboard"],
    },
    Group {
        name: "System",
        commands: &[
            "doctor",
            "version",
            "manual",
            "canary",
            "keys",
            "mcp",
            "plugins",
            "hooks",
            "prompt",
            "undo",
            "export",
            "backup",
            "import",
            "list",
            "remove",
            "search",
            "install",
            "package",
            "dashboard",
            "devices",
            "automations",
        ],
        in_session: &["/hooks", "/prompt", "/mcp-auth", "/mcp-prompt", "/plugin-config", "/help"],
    },
];

pub static SUBCOMMANDS: &[(&str, &[&str])] = &[
    ("backup", &["now", "list", "restore", "status", "enable", "disable", "forget"]),
    ("devices", &["list", "approve", "decline", "revoke", "keys", "home", "lift"]),
    (
        "automations",
        &["list", "show", "enable", "disable", "remove", "runs"],
    ),
    ("sessions", &["clean", "verify", "accept"]),
    ("models", &["add", "list", "remove", "show", "edit", "default"]),
    (
        "plugins",
        &["list", "status", "new", "install", "remove", "enable", "disable"],
    ),
    (
        "config",
        &["show", "set", "get", "unset", "defaults", "check"],
    ),
    (
        "mcp",
        &[
            "add",
            "remove",
            "list",
            "status",
            "reconnect",
            "auth",
            "serve",
            "server",
            "relay",
        ],
    ),
    (
        "skills",
        &[
            "install", "list", "remove", "search", "expand", "refresh", "inspect", "show", "new",
            "test", "pin", "unpin",
        ],
    ),
    ("memory", &["summary", "list", "show"]),
    ("mode", &["list"]),
    (
        "agent",
        &[
            "install",
            "uninstall",
            "search",
            "info",
            "activate",
            "pause",
            "resume",
            "terminate",
            "status",
            "list",
            "update",
            "messages",
            "memory",
            "budget",
            "access",
            "wake",
            "assistant",
        ],
    ),
    ("team", &["install", "uninstall", "list", "show", "tasks"]),
    ("task", &["show", "list", "assign", "cancel"]),
    ("project", &["list", "show", "close", "reopen", "remove", "delete", "share", "reset-seq"]),
    ("scoreboard", &["show", "history"]),
];

pub const INSIDE_A_SANDBOX: &str = "This `resolute` runs inside a session's tool sandbox or filesystem boundary. The session's tool filesystem boundary prevents this command from reading Resolute's data folder, so it cannot report on the running installation. The manual and help subcommands work here when invoked with the running executable; the operator must run installation commands in their own terminal, from their own shell outside this tool boundary.";

pub fn run_by_a_tool_in_a_sandbox(root: &std::path::Path) -> bool {
    if std::env::var_os(crate::sandbox::kill::PROCESS_OWNER).is_none() { return false; }
    let layout = crate::storage::Layout::at(root.to_path_buf());
    std::fs::read_dir(root).is_err() || std::fs::File::open(layout.config()).is_err()
}

pub(crate) fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

pub fn operator_name() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .ok()
        .filter(|u| !u.trim().is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

pub fn known_command(verb: &str) -> bool {
    GROUPS.iter().any(|group| group.commands.contains(&verb)) || advertised_verb(verb)
}

pub fn advertised_verb(verb: &str) -> bool {
    help_cmd::COMMANDS.lines().any(|line| {
        line.trim_start_matches("usage: ")
            .split(" | ")
            .filter_map(|clause| clause.trim().strip_prefix("resolute "))
            .any(|rest| rest.split_whitespace().next() == Some(verb))
    })
}

pub fn group_of(verb: &str) -> Option<&'static Group> {
    GROUPS
        .iter()
        .find(|group| group.commands.contains(&verb) || group.in_session.contains(&verb))
}

pub fn subcommands(verb: &str) -> &'static [&'static str] {
    SUBCOMMANDS
        .iter()
        .find(|(name, _)| *name == verb)
        .map(|(_, subs)| *subs)
        .unwrap_or(&[])
}

pub fn slash_commands() -> Vec<&'static str> {
    GROUPS
        .iter()
        .flat_map(|group| group.in_session.iter().copied())
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readers {
    EveryCommand,
    These(&'static [&'static str]),
}

impl Readers {
    pub fn reads(self, verb: &str) -> bool {
        match self {
            Readers::EveryCommand => true,
            Readers::These(named) => named.contains(&verb),
        }
    }

    pub fn which_commands(self) -> String {
        match self {
            Readers::EveryCommand => "every command".to_string(),
            Readers::These(named) => named.join(", "),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlobalFlag {
    pub flag: &'static str,
    pub takes_value: bool,
    pub description: &'static str,
    pub read_by: Readers,
}

pub static GLOBAL_FLAGS: &[GlobalFlag] = &[
    GlobalFlag {
        flag: "--config",
        takes_value: true,
        description: "Override config file path",
        read_by: Readers::EveryCommand,
    },
    GlobalFlag {
        flag: "--project",
        takes_value: true,
        description: "Override project directory (run as if cwd is this project)",
        read_by: Readers::EveryCommand,
    },
    GlobalFlag {
        flag: "--json",
        takes_value: false,
        description: "Output as JSON for scripting; run and resume stream one JSON event per line and still ask before a tool that needs permission",
        read_by: Readers::These(&[
            "run", "resume", "doctor", "usage", "sessions", "list", "scoreboard", "version",
            "hooks", "skills", "mode", "memory", "agent", "project", "models", "plugins",
            "keys", "team", "task", "prompt", "mcp", "daemon", "canary", "grants", "config",
        ]),
    },
    GlobalFlag {
        flag: "--quiet",
        takes_value: false,
        description: "Suppress the success line of config set and unset, cache clear, hooks on and off, mcp add and remove, grants revoke, kill, end and detach",
        read_by: Readers::These(&[
            "config", "cache", "hooks", "mcp", "grants", "kill", "end", "detach",
        ]),
    },
    GlobalFlag {
        flag: "--verbose",
        takes_value: false,
        description: "More detail where a command has more to say: with log --context, a per-turn token table and the cabinet lines; run and resume print the same with or without it",
        read_by: Readers::These(&["run", "resume", "log"]),
    },
    GlobalFlag {
        flag: "--no-color",
        takes_value: false,
        description: "Disable color output",
        read_by: Readers::EveryCommand,
    },
];

pub fn require_regular_file(path: &std::path::Path, what: &str) -> Result<(), String> {
    match std::fs::metadata(path) {
        Ok(meta) if !meta.is_file() => Err(format!(
            "{} is not a regular file, so there is no {what} to read there.",
            path.display()
        )),
        Ok(_) | Err(_) => Ok(()),
    }
}

pub fn global_flag(flag: &str) -> Option<&'static GlobalFlag> {
    GLOBAL_FLAGS.iter().find(|f| f.flag == flag)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Globals {
    pub config: Option<String>,
    pub project: Option<String>,
    pub json: bool,
    pub quiet: bool,
    pub verbose: bool,
    pub no_color: bool,
    pub rest: Vec<String>,
}

pub fn asks_for_help(args: &[&str]) -> bool {
    let mut words = args.iter().skip(1);
    while let Some(word) = words.next() {
        if *word == "--" { break; }
        if flags::takes_value(args, word) { words.next(); }
        else if matches!(*word, "--help" | "-h") { return true; }
    }
    false
}

pub fn parse_globals(args: &[&str]) -> Result<Globals, String> {
    let mut out = Globals::default();
    let mut command = Vec::new();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        if let Some(global) = global_flag(word) {
            if global.takes_value { words.next(); }
        } else {
            command.push(*word);
        }
    }
    let mut iter = args.iter().peekable();
    while let Some(arg) = iter.next() {
        if *arg == "--" {
            out.rest.push(arg.to_string());
            out.rest.extend(iter.map(|a| a.to_string()));
            break;
        }
        if flags::takes_value(&command, arg) {
            out.rest.push(arg.to_string());
            if let Some(value) = iter.next() { out.rest.push(value.to_string()); }
            continue;
        }
        if !out.rest.is_empty() && flags::claims_switch(&command, arg) {
            out.rest.push(arg.to_string());
            continue;
        }
        let Some(known) = global_flag(arg) else {
            out.rest.push((*arg).to_string());
            continue;
        };
        if known.takes_value {
            let Some(value) = iter.next() else {
                return Err(format!(
                    "Flag `{arg}` needs a value. {}",
                    flags::where_it_is_written_down(&command)
                ));
            };
            match known.flag {
                "--config" => out.config = Some((*value).to_string()),
                "--project" => out.project = Some((*value).to_string()),
                other => {
                    return Err(format!(
                        "flag `{other}` takes a value and nothing reads it. This is a bug."
                    ));
                }
            }
            continue;
        }
        match known.flag {
            "--json" => out.json = true,
            "--quiet" => out.quiet = true,
            "--verbose" => out.verbose = true,
            "--no-color" => out.no_color = true,
            other => {
                return Err(format!(
                    "flag `{other}` is declared global and nothing reads it. This is a bug."
                ));
            }
        }
    }
    let rest = out.rest.iter().map(String::as_str).collect::<Vec<_>>();
    flags::validate(&rest)?;
    Ok(out)
}

pub fn readers_of(flag: &str) -> Readers {
    global_flag(flag)
        .map(|held| held.read_by)
        .unwrap_or(Readers::These(&[]))
}

pub fn json_supported(verb: &str) -> bool {
    readers_of("--json").reads(verb)
}

pub fn unsupported_global(verb: &str, globals: &Globals) -> Option<String> {
    let asked: [(bool, &str); 3] = [
        (globals.json, "--json"),
        (globals.quiet, "--quiet"),
        (globals.verbose, "--verbose"),
    ];
    asked
        .iter()
        .find(|(asked, flag)| *asked && !readers_of(flag).reads(verb))
        .map(|(_, flag)| unsupported_global_message(verb, flag, readers_of(flag)))
}

fn unsupported_global_message(verb: &str, flag: &str, readers: Readers) -> String {
    Message::error(
        &format!("resolute {verb}"),
        &format!(
            "`{flag}` is not one this command reads, and it will not print ordinary \
             output as though it were"
        ),
        &format!(
            "These read it: {}. Run `resolute {verb}` without it.",
            readers.which_commands()
        ),
    )
}

pub fn json_not_printed(command: &str, forms: &str) -> std::process::ExitCode {
    eprintln!(
        "{}",
        Message::error(
            &format!("resolute {command}"),
            &format!("`resolute {command}` prints no JSON"),
            &format!("`--json` is read by {forms}. Run `resolute {command}` without it."),
        )
    );
    Exit::General.into()
}

pub fn json_output_shape(verb: &str) -> JsonShape {
    match verb {
        "run" | "resume" => JsonShape::EventStream,
        _ => JsonShape::Document,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsonShape {
    Document,
    EventStream,
}

pub const ERROR_PREFIX: &str = "Error:";
pub const WARNING_PREFIX: &str = "Warning:";

pub struct Message;

impl Message {
    pub fn error(command: &str, problem: &str, next_step: &str) -> String {
        let problem = problem.trim_end();
        let stop = if problem.ends_with(['.', '!', '?', ':']) {
            ""
        } else {
            "."
        };
        let next_step = next_step.trim();
        if next_step.is_empty() {
            format!("{ERROR_PREFIX} `{command}`: {problem}{stop}")
        } else {
            format!("{ERROR_PREFIX} `{command}`: {problem}{stop} {next_step}")
        }
    }

    pub fn warning(problem: &str) -> String {
        format!("{WARNING_PREFIX} {problem}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_that_takes_project_as_its_own_switch_is_given_it() {
        let bare = parse_globals(&["usage", "--project"]).expect("usage takes --project");
        assert_eq!(bare.rest, vec!["usage", "--project"]);
        assert_eq!(bare.project, None);

        let named = parse_globals(&["usage", "--project", "/some/where"]).expect("and a path");
        assert_eq!(named.rest, vec!["usage", "--project", "/some/where"]);
        assert_eq!(named.project, None);

        let global = parse_globals(&["--project", "/else", "usage"]).expect("the global");
        assert_eq!(global.project.as_deref(), Some("/else"));
        assert_eq!(global.rest, vec!["usage"]);

        let run = parse_globals(&["run", "--project", "/else", "go"]).expect("run's global");
        assert_eq!(run.project.as_deref(), Some("/else"));
    }

    #[test]
    fn an_error_line_ends_in_exactly_one_stop_and_no_trailing_space() {
        for (problem, next) in [
            ("Session x is not running in this daemon.", ""),
            ("Session x is not running in this daemon", ""),
            ("that file is not readable", "Check the path."),
            ("that file is not readable.", "Check the path."),
            ("no such thing?", ""),
            ("nothing to do:", "Try `resolute help`."),
        ] {
            let line = Message::error("resolute x", problem, next);
            assert!(
                !line.ends_with(' '),
                "an error line ends in a space: {line:?}"
            );
            assert!(!line.contains(".."), "a doubled full stop: {line:?}");
            assert!(
                line.starts_with("Error: `resolute x`: "),
                "the command that failed is not named: {line:?}"
            );
        }
        assert_eq!(
            Message::error("resolute x", "it broke", ""),
            "Error: `resolute x`: it broke."
        );
        assert_eq!(
            Message::error("resolute x", "it broke", "Try again."),
            "Error: `resolute x`: it broke. Try again."
        );
    }

    #[test]
    fn the_exit_codes_are_the_declared_numbers() {
        assert_eq!(Exit::Success.code(), 0);
        assert_eq!(Exit::General.code(), 1);
        assert_eq!(Exit::PermissionDenied.code(), 2);
        assert_eq!(Exit::Config.code(), 3);
        assert_eq!(Exit::Network.code(), 4);
        assert_eq!(Exit::NotFound.code(), 5);
        assert_eq!(Exit::Sandbox.code(), 6);
        assert_eq!(Exit::BudgetExceeded.code(), 7);
        assert_eq!(Exit::CleanupNeeded.code(), 8);
    }

    #[test]
    fn every_code_is_used_once_and_has_a_meaning() {
        assert_eq!(EXIT_CODES.len(), 9);
        let mut seen = Vec::new();
        for exit in EXIT_CODES {
            assert!(!seen.contains(&exit.code()), "{exit:?} duplicates a code");
            assert!(!exit.meaning().is_empty(), "{exit:?}");
            seen.push(exit.code());
        }
    }

    #[test]
    fn every_exit_the_enum_declares_is_in_the_list() {
        let every = [
            Exit::Success,
            Exit::General,
            Exit::PermissionDenied,
            Exit::Config,
            Exit::Network,
            Exit::NotFound,
            Exit::Sandbox,
            Exit::BudgetExceeded,
            Exit::CleanupNeeded,
        ];
        for exit in every {
            match exit {
                Exit::Success
                | Exit::General
                | Exit::PermissionDenied
                | Exit::Config
                | Exit::Network
                | Exit::NotFound
                | Exit::Sandbox
                | Exit::BudgetExceeded
                | Exit::CleanupNeeded => {}
            }
            assert!(
                EXIT_CODES.contains(&exit),
                "{exit:?} is a code the binary can return and the list does not carry"
            );
        }
        assert_eq!(EXIT_CODES.len(), every.len());
    }

    #[test]
    fn only_zero_is_success() {
        assert_eq!(Exit::Success.code(), 0);
        let failures: Vec<&Exit> = EXIT_CODES.iter().filter(|e| **e != Exit::Success).collect();
        assert!(
            !failures.is_empty(),
            "the list carries no code but success, so no failure code was checked against zero"
        );
        for exit in failures {
            assert_ne!(exit.code(), 0, "{exit:?}");
        }
    }

    #[test]
    fn there_are_thirteen_command_groups() {
        assert_eq!(GROUPS.len(), 13);
        for group in GROUPS {
            assert!(
                !group.commands.is_empty() || !group.in_session.is_empty(),
                "{} has no commands at all",
                group.name
            );
        }
    }

    #[test]
    fn the_session_group_carries_the_marquee_command() {
        let session = group_of("run").unwrap();
        assert_eq!(session.name, "Session");
        assert_eq!(session.commands.len(), 7);
    }

    #[test]
    fn a_context_group_exists_with_only_an_in_session_command() {
        let context = GROUPS.iter().find(|g| g.name == "Context").unwrap();
        assert!(context.commands.is_empty());
        assert_eq!(context.in_session, &["/context"]);
    }

    #[test]
    fn the_slash_commands_are_the_declared_ones() {
        let mut slashes = slash_commands();
        slashes.sort();
        slashes.dedup();
        assert_eq!(
            slashes,
            vec![
                "/agent",
                "/clear",
                "/context",
                "/end",
                "/help",
                "/hooks",
                "/mcp-auth",
                "/mcp-prompt",
                "/memory",
                "/mode",
                "/model",
                "/model-config",
                "/plan",
                "/plugin-config",
                "/prompt",
                "/rebel",
                "/rebel-config",
                "/scoreboard",
                "/skills",
                "/unlock",
                "/web-config",
            ]
        );
    }

    #[test]
    fn every_command_the_in_session_help_offers_is_one_a_group_declares() {
        let help = crate::cli::slash::HELP;
        let mut offered: Vec<&str> = help
            .split_whitespace()
            .filter(|word| word.starts_with('/') && word.len() > 2)
            .map(|word| word.trim_end_matches(|c: char| !c.is_ascii_alphanumeric()))
            .filter(|word| {
                word[1..]
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '-')
            })
            .collect();
        offered.sort_unstable();
        offered.dedup();

        assert!(
            offered.len() > 12,
            "the in-session help scanner found only {} command(s): {offered:?}",
            offered.len()
        );

        let declared = slash_commands();
        for command in &offered {
            assert!(
                declared.contains(command),
                "`/help` offers `{command}` and no group declares it, so \
                 `resolute help {command}` denies a command the product \
                 implements: {declared:?}"
            );
        }
    }

    #[test]
    fn an_unknown_verb_is_not_a_command() {
        assert!(known_command("agent"));
        assert!(known_command("scoreboard"));
        assert!(!known_command("deploy"));
        assert!(!known_command("/mode"));
        assert!(group_of("/mode").is_some());
    }

    #[test]
    fn the_enumerated_subcommands_match_the_declared_lists() {
        assert_eq!(
            subcommands("config"),
            &["show", "set", "get", "unset", "defaults", "check"]
        );
        assert_eq!(subcommands("project"), &["list", "show", "close", "reopen", "remove", "delete", "share", "reset-seq"]);
        assert_eq!(subcommands("scoreboard"), &["show", "history"]);
        assert_eq!(subcommands("agent").len(), 17);
        for verb in ["uninstall", "search", "info", "wake"] {
            assert!(subcommands("agent").contains(&verb), "{verb}");
        }
        assert_eq!(subcommands("team").len(), 5);
        assert!(subcommands("doctor").is_empty());
    }

    #[test]
    fn the_agent_team_task_project_and_scoreboard_groups_are_declared() {
        for name in ["Agent", "Team", "Task", "Project", "Scoreboard"] {
            assert!(GROUPS.iter().any(|g| g.name == name), "{name}");
        }
    }

    #[test]
    fn every_global_flag_is_named_once_and_resolves_to_itself() {
        let mut seen: Vec<&str> = GLOBAL_FLAGS.iter().map(|flag| flag.flag).collect();
        let before = seen.len();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(before, seen.len(), "two global flags share a name");
        assert!(before >= 4, "{before} global flags is too few to be the table");
        for flag in GLOBAL_FLAGS {
            assert!(
                flag.flag.starts_with("--"),
                "`{}` is offered as a flag and is not written as one",
                flag.flag
            );
            assert_eq!(
                global_flag(flag.flag).map(|held| held.flag),
                Some(flag.flag),
                "`{}` is in the table and cannot be looked up in it",
                flag.flag
            );
        }
    }

    #[test]
    fn the_two_value_taking_flags_are_config_and_project() {
        for flag in GLOBAL_FLAGS {
            let expected = matches!(flag.flag, "--config" | "--project");
            assert_eq!(flag.takes_value, expected, "{}", flag.flag);
        }
    }

    #[test]
    fn globals_are_split_out_of_the_argument_list() {
        let parsed = parse_globals(&[
            "sessions",
            "--json",
            "--limit",
            "5",
            "--project",
            "/home/user/proj",
        ])
        .unwrap();
        assert!(parsed.json);
        assert_eq!(parsed.project.as_deref(), Some("/home/user/proj"));
        assert_eq!(parsed.rest, vec!["sessions", "--limit", "5"]);
    }

    #[test]
    fn an_unknown_flag_is_left_for_the_subcommand_to_reject() {
        let parsed = parse_globals(&["log", "--raw"]).unwrap();
        assert_eq!(parsed.rest, vec!["log", "--raw"]);
    }

    #[test]
    fn a_value_flag_with_no_value_is_an_error_not_a_silent_none() {
        assert!(parse_globals(&["config", "show", "--config"]).is_err());
    }

    #[test]
    fn the_flags_can_appear_before_or_after_the_verb() {
        let before = parse_globals(&["--verbose", "doctor"]).unwrap();
        let after = parse_globals(&["doctor", "--verbose"]).unwrap();
        assert!(before.verbose && after.verbose);
        assert_eq!(before.rest, after.rest);
    }

    #[test]
    fn run_is_the_one_command_whose_json_is_a_stream() {
        assert_eq!(json_output_shape("run"), JsonShape::EventStream);
        assert_eq!(json_output_shape("sessions"), JsonShape::Document);
    }

    #[test]
    fn an_error_names_the_command_the_problem_and_a_next_step() {
        let message = Message::error(
            "resolute agent activate scout",
            "agent `scout` is not installed",
            "Run `resolute agent list` to see what is installed.",
        );
        assert!(message.starts_with("Error:"));
        assert!(message.contains("resolute agent activate scout"));
        assert!(message.contains("not installed"));
        assert!(message.contains("Run `resolute agent list`"));
    }

    #[test]
    fn a_warning_carries_no_exit_code_to_change() {
        assert!(Message::warning("no allowlist configured").starts_with("Warning:"));
    }

    #[test]
    fn an_exit_converts_to_the_process_code() {
        let code: std::process::ExitCode = Exit::NotFound.into();
        assert_eq!(
            format!("{code:?}"),
            format!("{:?}", std::process::ExitCode::from(5))
        );
    }
}

pub mod table;
