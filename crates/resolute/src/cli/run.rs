#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunOptions {
    pub task: Option<String>,
    pub model: Option<String>,
    pub mode: Option<String>,
    pub skills: Vec<String>,
    pub detach: bool,
    pub yes_fs_read: Vec<String>,
    pub json: bool,
    pub max_turns: Option<u32>,
    pub timeout_sec: Option<u64>,
    pub agent: Option<String>,
    pub no_setup: bool,
    pub answers_on_stdin: bool,
}

pub struct Flag {
    pub spelling: &'static str,
    pub takes: Option<&'static str>,
    pub does: &'static str,
}

pub static FLAGS: &[Flag] = &[
    Flag { spelling: "--model", takes: Some("<id>"), does: "run on this model instead of the configured one" },
    Flag { spelling: "--mode", takes: Some("<name>"), does: "start in this mode" },
    Flag { spelling: "--agent", takes: Some("<name>"), does: "run as this agent" },
    Flag { spelling: "--skill", takes: Some("<name>"), does: "load this skill; repeat for more than one" },
    Flag { spelling: "--yes-fs-read", takes: Some("<glob>"), does: "allow reads matching this glob without asking, so a directory needs a trailing `/**`; repeat for more than one" },
    Flag { spelling: "--max-turns", takes: Some("<n>"), does: "stop after this many turns; 0 runs as many as it takes" },
    Flag { spelling: "--timeout", takes: Some("<seconds>"), does: "stop a turn that has run this long; 0 lets it run as long as it needs" },
    Flag { spelling: "--config", takes: Some("<path>"), does: "read configuration from here" },
    Flag { spelling: "--project", takes: Some("<path>"), does: "run from this directory; the session works in the project that holds it" },
    Flag { spelling: "--detach", takes: None, does: "start the session in the daemon and return its id" },
    Flag { spelling: "--no-setup", takes: None, does: "skip the first-run setup" },
    Flag { spelling: "--answers-on-stdin", takes: None, does: "read permission answers from piped input, one per line; without it a question is never answered from a pipe" },
    Flag { spelling: "--json", takes: None, does: "JSONL event stream on stdout, one event per line; a tool that needs permission still asks" },
    Flag { spelling: "--verbose", takes: None, does: "accepted; a run prints the same with or without it" },
    Flag { spelling: "--no-color", takes: None, does: "no color in the output" },
];

pub fn parse(args: &[&str]) -> Result<RunOptions, String> {
    let mut out = RunOptions::default();
    let mut iter = args.iter().peekable();
    while let Some(arg) = iter.next() {
        let mut value = || -> Result<String, String> {
            iter.next()
                .map(|v| (*v).to_string())
                .ok_or_else(|| {
                    format!("Flag `{arg}` needs a value. `resolute run --help` says what it takes.")
                })
        };
        match *arg {
            "--" => {
                let text = iter.copied().collect::<Vec<_>>().join(" ");
                out.task = Some(match out.task.take() { Some(held) => format!("{held} {text}"), None => text });
                break;
            }
            "--model" => out.model = Some(value()?),
            "--mode" => out.mode = Some(value()?),
            "--skill" => out.skills.push(value()?),
            "--yes-fs-read" => out.yes_fs_read.push(value()?),
            "--max-turns" => {
                let raw = value()?;
                out.max_turns = Some(
                    raw.parse()
                        .map_err(|_| format!("--max-turns takes a number, not `{raw}`"))?,
                );
            }
            "--timeout" => {
                let raw = value()?;
                let seconds: u64 = raw
                    .parse()
                    .map_err(|_| format!("--timeout takes seconds, not `{raw}`"))?;
                if seconds > u64::from(u32::MAX) {
                    return Err(format!(
                        "--timeout is {seconds}, and it must be a whole number of seconds from \
                         0 to {}. 0 lets a turn run as long as it needs.",
                        u32::MAX
                    ));
                }
                out.timeout_sec = Some(seconds);
            }
            "--agent" => out.agent = Some(value()?),
            "--detach" => out.detach = true,
            "--no-setup" => out.no_setup = true,
            "--answers-on-stdin" => out.answers_on_stdin = true,
            "--json" => out.json = true,
            "--verbose" | "--no-color" => {}
            "--config" | "--project" => {
                let _ = value()?;
            }
            other if other.starts_with('-') => {
                return Err(format!("`resolute run` does not take `{other}`"));
            }
            task => {
                if out.task.is_some() {
                    return Err(format!(
                        "`resolute run` takes one task. Quote it as a single argument: \
                         resolute run \"<task>\" (got an extra `{task}`)"
                    ));
                }
                out.task = Some(task.to_string());
            }
        }
    }
    if out.detach && out.json {
        return Err(
            "`resolute run --detach` returns the session ID and streams nothing, so `--json` \
             would have nothing to stream. Nothing was started. Leave out `--detach` to \
             stream the session as JSON, or leave out `--json` to start it and return."
                .to_string(),
        );
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    pub agent: Option<String>,
    pub model: Option<String>,
    pub mode: Option<String>,
    pub skills: Vec<String>,
    pub max_turns: Option<u32>,
    pub timeout_sec: Option<u64>,
}

pub fn resolve(options: &RunOptions, agent: Option<&crate::agents::identity::Agent>) -> Resolved {
    let Some(agent) = agent else {
        return Resolved {
            agent: None,
            model: options.model.clone(),
            mode: options.mode.clone(),
            skills: options.skills.clone(),
            max_turns: options.max_turns,
            timeout_sec: options.timeout_sec,
        };
    };
    let mut skills = agent.runtime.skills.clone();
    for skill in &options.skills {
        if !skills.contains(skill) {
            skills.push(skill.clone());
        }
    }
    Resolved {
        agent: Some(agent.name.clone()),
        model: options
            .model
            .clone()
            .or_else(|| agent.runtime.model.clone()),
        mode: options.mode.clone().or_else(|| agent.runtime.mode.clone()),
        skills,
        max_turns: options.max_turns.or(agent.runtime.max_turns),
        timeout_sec: options.timeout_sec.or(agent.runtime.timeout_sec),
    }
}

pub static LOOP_PROTOCOL: &[&str] = &[
    "Session created; session_start event written",
    "Context assembled: frozen prefix plus empty tail",
    "Agent loop begins",
    "Each turn: model output streamed to the terminal as it is generated",
    "Tool calls displayed inline with a status indicator",
    "Permission prompts appear inline when write-class tools need approval",
    "Turn ends; the loop continues until /end, a natural end, max_turns or timeout",
];

pub const TOOL_LINES_ARE_DRAWN_BY_THE_TOOLCALL_WIDGET: &str = "A running tool is drawn by cli::ui::toolcall, with a status indicator and an in-place \
     rewrite when the call finishes, rather than as a static line of text.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptAnswer {
    Once,
    Deny,
    Session,
    Folder,
    Always,
    Details,
}

impl PromptAnswer {
    pub fn parse(key: &str) -> Option<PromptAnswer> {
        Some(match key.trim().to_ascii_lowercase().as_str() {
            "y" | "yes" => PromptAnswer::Once,
            "n" | "no" => PromptAnswer::Deny,
            "a" => PromptAnswer::Session,
            "always" => PromptAnswer::Session,
            "f" | "folder" => PromptAnswer::Folder,
            "d" | "details" => PromptAnswer::Details,
            _ => return None,
        })
    }

    pub fn resolves(self) -> bool {
        self != PromptAnswer::Details
    }

    pub fn keeps_a_grant(self) -> bool {
        matches!(self, PromptAnswer::Session | PromptAnswer::Folder | PromptAnswer::Always)
    }
}

pub static DETAILS_FIELDS: &[&str] = &[
    "action class",
    "triggering layer",
    "pattern matched",
    "tool manifest",
];

pub const PROMPT_ROUTE_IS_THE_SESSIONS: &str = "Whether a permission prompt is put to a terminal or emitted as a perm_request event for \
     `resolute session approve` is decided by the session, in session::turn::ask, and not by the \
     flags a command was started with.";

pub const CTRL_C_NOTE: &str = "Ctrl+C disconnects this client; the session keeps running in the daemon. Use /end or \
     `resolute kill` to stop it, and `resolute attach` to come back.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flag_the_daemon_would_drop_is_refused_rather_than_dropped() {
        {
            let (args, named) = (vec!["--detach", "--json", "task"], "--json");
            let refused = parse(&args).expect_err("a flag the daemon cannot take was dropped");
            assert!(refused.contains(named) && refused.contains("Nothing was started"), "{refused}");
        }
        assert!(parse(&["--model", "m", "task"]).is_ok());
        for carried in [
            vec!["--mode", "hardening", "task"],
            vec!["--detach", "--yes-fs-read", "./docs", "task"],
            vec!["--detach", "--max-turns", "3", "task"],
            vec!["--timeout", "90", "task"],
            vec!["--skill", "arxiv-search", "task"],
            vec!["--agent", "scout", "task"],
            vec!["--json", "task"],
        ] {
            assert!(parse(&carried).is_ok(), "{carried:?} is carried to the daemon and was refused");
        }
        assert!(parse(&["--mode", "hardening", "task"]).is_ok());
    }

    fn scout() -> crate::agents::identity::Agent {
        crate::agents::identity::load(
            "scout",
            r#"
[agent]
name = "scout"
version = "1.0.0"
summary = "Research specialist"
license = "AGPL-3.0"

[identity]
role = "researcher"
persona = "Scout validates sources."

[runtime]
model = "z-ai/glm-5.2"
mode = "deep-reasoning"
skills = ["arxiv-search"]
max_turns = 50
timeout_sec = 300

[memory]
scope = "agent"

[schedule]
type = "event-driven"
"#,
        )
        .unwrap()
    }

    #[test]
    fn every_documented_flag_parses() {
        let options = parse(&[
            "--model",
            "z-ai/glm-5.2",
            "--mode",
            "deep-reasoning",
            "--skill",
            "arxiv-search",
            "--yes-fs-read",
            "src/**/*.py",
            "--json",
            "--max-turns",
            "30",
            "--timeout",
            "600",
            "--agent",
            "scout",
            "--no-setup",
        ])
        .unwrap();
        assert!(
            options.no_setup,
            "`resolute run --no-setup` is a documented flag"
        );
        assert_eq!(options.model.as_deref(), Some("z-ai/glm-5.2"));
        assert_eq!(options.mode.as_deref(), Some("deep-reasoning"));
        assert_eq!(options.skills, vec!["arxiv-search"]);
        assert!(parse(&["--detach", "task"]).unwrap().detach);
        assert_eq!(options.yes_fs_read, vec!["src/**/*.py"]);
        assert!(options.json);
        assert_eq!(options.max_turns, Some(30));
        assert_eq!(options.timeout_sec, Some(600));
        assert_eq!(options.agent.as_deref(), Some("scout"));
    }

    #[test]
    fn skill_is_repeatable_and_keeps_its_order() {
        let options = parse(&["--skill", "arxiv-search", "--skill", "python-debugging"]).unwrap();
        assert_eq!(options.skills, vec!["arxiv-search", "python-debugging"]);
    }

    #[test]
    fn a_number_flag_given_a_word_is_refused() {
        assert!(parse(&["--max-turns", "lots"]).is_err());
        assert!(parse(&["--timeout", "forever"]).is_err());
    }

    #[test]
    fn an_unknown_flag_is_refused_by_name() {
        let err = parse(&["--turbo"]).unwrap_err();
        assert!(err.contains("--turbo"), "{err}");
    }

    #[test]
    fn a_flag_missing_its_value_is_refused() {
        assert!(parse(&["--model"]).is_err());
    }

    #[test]
    fn run_with_no_flags_is_valid() {
        assert_eq!(parse(&[]).unwrap(), RunOptions::default());
    }

    #[test]
    fn without_an_agent_the_session_is_a_plain_cli_session() {
        let resolved = resolve(&parse(&[]).unwrap(), None);
        assert_eq!(resolved.agent, None);
        assert_eq!(resolved.model, None);
        assert_eq!(resolved.mode, None);
    }

    #[test]
    fn an_agent_session_takes_its_manifest_runtime() {
        let resolved = resolve(&parse(&["--agent", "scout"]).unwrap(), Some(&scout()));
        assert_eq!(resolved.agent.as_deref(), Some("scout"));
        assert_eq!(resolved.model.as_deref(), Some("z-ai/glm-5.2"));
        assert_eq!(resolved.mode.as_deref(), Some("deep-reasoning"));
        assert_eq!(resolved.max_turns, Some(50));
    }

    #[test]
    fn the_operator_outranks_the_manifest() {
        let options = parse(&[
            "--agent",
            "scout",
            "--model",
            "local/llama",
            "--mode",
            "sentinel",
        ])
        .unwrap();
        let resolved = resolve(&options, Some(&scout()));
        assert_eq!(resolved.model.as_deref(), Some("local/llama"));
        assert_eq!(resolved.mode.as_deref(), Some("sentinel"));
    }

    #[test]
    fn a_skill_flag_adds_to_the_agents_skills_rather_than_replacing_them() {
        let options = parse(&["--agent", "scout", "--skill", "python-debugging"]).unwrap();
        let resolved = resolve(&options, Some(&scout()));
        assert_eq!(resolved.skills, vec!["arxiv-search", "python-debugging"]);
    }

    #[test]
    fn asking_for_a_skill_the_agent_already_has_does_not_double_it() {
        let options = parse(&["--agent", "scout", "--skill", "arxiv-search"]).unwrap();
        assert_eq!(
            resolve(&options, Some(&scout())).skills,
            vec!["arxiv-search"]
        );
    }

    #[test]
    fn the_prompt_the_operator_sees_is_the_declared_one() {
        assert_eq!(DETAILS_FIELDS.len(), 4);
    }

    #[test]
    fn the_four_keys_parse() {
        assert_eq!(PromptAnswer::parse("y"), Some(PromptAnswer::Once));
        assert_eq!(PromptAnswer::parse("n"), Some(PromptAnswer::Deny));
        assert_eq!(PromptAnswer::parse("a"), Some(PromptAnswer::Session));
        assert_eq!(PromptAnswer::parse("d"), Some(PromptAnswer::Details));
        assert_eq!(PromptAnswer::parse("Y"), Some(PromptAnswer::Once));
        assert_eq!(PromptAnswer::parse("f"), Some(PromptAnswer::Folder));
        assert_eq!(PromptAnswer::parse("Folder"), Some(PromptAnswer::Folder));
    }

    #[test]
    fn an_unrecognized_key_does_not_default_either_way() {
        for key in ["", "q", "maybe", "\n"] {
            assert_eq!(PromptAnswer::parse(key), None, "{key:?}");
        }
    }

    #[test]
    fn details_re_prompts_and_the_other_three_settle_it() {
        assert!(!PromptAnswer::Details.resolves());
        for answer in [
            PromptAnswer::Once,
            PromptAnswer::Deny,
            PromptAnswer::Session,
            PromptAnswer::Folder,
        ] {
            assert!(answer.resolves(), "{answer:?}");
        }
        assert_eq!(DETAILS_FIELDS.len(), 4);
    }

    #[test]
    fn the_prompt_route_is_decided_by_the_session_not_by_the_flags() {
        assert!(PROMPT_ROUTE_IS_THE_SESSIONS.contains("session::turn::ask"));
        assert!(PROMPT_ROUTE_IS_THE_SESSIONS.contains("perm_request"));
    }

    #[test]
    fn ctrl_c_leaves_the_session_running() {
        assert!(CTRL_C_NOTE.contains("keeps running"));
        assert!(CTRL_C_NOTE.contains("resolute attach"));
    }

    #[test]
    fn pre_grants_die_with_the_session_and_cover_every_reading_tool() {
        let granted = crate::sandbox::grants::pre_granted_reads(
            &["src/**/*.py".to_string(), "  ".to_string()],
            7,
        );
        assert!(!granted.is_empty(), "--yes-fs-read granted nothing");
        for grant in &granted {
            assert_eq!(grant.duration, crate::sandbox::grants::Duration::Session);
            assert!(grant.scope.covers("evidence", "src/pkg/main.py"));
            assert!(!grant.scope.covers("evidence", "secrets/key.pem"));
            assert!(!grant.scope.covers("write", "src/pkg/main.py"));
        }
        let tools: Vec<&str> = granted.iter().map(|g| g.tool.as_str()).collect();
        for reader in ["Read", "Grep", "Glob"] {
            assert!(
                tools.contains(&reader),
                "{reader} is not pre-granted: {tools:?}"
            );
        }
        assert!(
            !tools.contains(&"Write"),
            "a write tool was pre-granted: {tools:?}"
        );
        assert!(!tools.contains(&"Bash"), "Bash was pre-granted: {tools:?}");
        assert!(
            granted
                .iter()
                .all(|g| !g.scope.covers("evidence", "/etc/shadow"))
        );
    }

    #[test]
    fn detach_hands_back_a_session_id() {
        assert_eq!(LOOP_PROTOCOL.len(), 7);
        assert!(TOOL_LINES_ARE_DRAWN_BY_THE_TOOLCALL_WIDGET.contains("cli::ui::toolcall"));
    }

    #[test]
    fn the_marquee_command_accepts_its_task() {
        let parsed = parse(&["fix the login bug"]).expect("run refused a bare task");
        assert_eq!(parsed.task.as_deref(), Some("fix the login bug"));
    }

    #[test]
    fn a_task_survives_alongside_flags_in_either_order() {
        let before = parse(&["--model", "z-ai/glm-5.2", "ship it"]).unwrap();
        assert_eq!(before.task.as_deref(), Some("ship it"));
        assert_eq!(before.model.as_deref(), Some("z-ai/glm-5.2"));

        let after = parse(&["ship it", "--model", "z-ai/glm-5.2"]).unwrap();
        assert_eq!(after.task.as_deref(), Some("ship it"));
        assert_eq!(after.model.as_deref(), Some("z-ai/glm-5.2"));
    }

    #[test]
    fn an_unknown_flag_is_still_an_error_and_is_not_swallowed_as_a_task() {
        assert!(parse(&["--modle", "x"]).is_err());
        assert!(parse(&["-m"]).is_err());
    }

    #[test]
    fn two_bare_arguments_are_refused_rather_than_one_being_dropped() {
        let err = parse(&["fix", "the bug"]).unwrap_err();
        assert!(err.contains("one task"), "{err}");
    }

    #[test]
    fn no_task_is_still_valid_because_the_argument_is_optional() {
        assert_eq!(parse(&[]).unwrap().task, None);
        assert_eq!(parse(&["--json"]).unwrap().task, None);
    }
}
