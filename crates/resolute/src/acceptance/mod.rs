pub mod checklist;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Area {
    Runtime,
    Session,
    Product,
}

impl Area {
    pub fn label(self) -> &'static str {
        match self {
            Area::Runtime => "Runtime",
            Area::Session => "Working session",
            Area::Product => "Shipped product",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Needs {
    Nothing,
    LiveSession,
    ModelBackend,
    FreshMachine,
    ThirdParty,
    Harness(&'static [&'static str]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Test {
    pub area: Area,
    pub name: &'static str,
    pub procedure: &'static str,
    pub expected: &'static str,
    pub verification: &'static str,
    pub needs: Needs,
}

pub static TESTS: &[Test] = &[
    Test {
        area: Area::Runtime,
        name: "Session lifecycle",
        procedure: "Start session, detach, resume after daemon restart",
        expected: "Session resumes, JSONL replayable, identical context",
        verification: "resolute sessions, resolute log <id> --raw",
        needs: Needs::Harness(&["session_lifecycle_gate"]),
    },
    Test {
        area: Area::Runtime,
        name: "Configuration layering",
        procedure: "Set one key in three layers and an operator-held key in a project",
        expected: "The project wins a key it may set and is refused the sandbox",
        verification: "resolute config show",
        needs: Needs::Harness(&["configuration_and_first_run_gate"]),
    },
    Test {
        area: Area::Runtime,
        name: "First run",
        procedure: "Run a first run into an empty home and load what it wrote",
        expected: "A config.toml this binary reads with nothing to say about it",
        verification: "resolute setup, resolute config show",
        needs: Needs::Harness(&["configuration_and_first_run_gate"]),
    },
    Test {
        area: Area::Runtime,
        name: "Event schema",
        procedure: "Start session, generate events, validate against schema",
        expected: "All events validate against the event schema",
        verification: "resolute validate-schema <log_path>",
        needs: Needs::Nothing,
    },
    Test {
        area: Area::Runtime,
        name: "Model gateway",
        procedure: "Configure model, run session, verify completion",
        expected: "Model responds, model_turn events present",
        verification: "resolute run --model <id>, check model_turn events",
        needs: Needs::Harness(&["run_json_stream_gate"]),
    },
    Test {
        area: Area::Runtime,
        name: "Sandbox",
        procedure: "Run write-class tool, verify namespace isolation",
        expected: "Writes confined to project dir, no escape",
        verification: "resolute doctor (sandbox checks green)",
        needs: Needs::LiveSession,
    },
    Test {
        area: Area::Runtime,
        name: "Plugin host",
        procedure: "Install plugin, run session, invoke plugin tool",
        expected: "Plugin tool executes, crash isolation works",
        verification: "resolute mcp list, session log shows tool calls",
        needs: Needs::Harness(&["plugin_host_gate"]),
    },
    Test {
        area: Area::Runtime,
        name: "Daemon recovery",
        procedure: "Kill daemon, restart, resume sessions",
        expected: "Sessions recover from event log",
        verification: "resolute sessions after restart",
        needs: Needs::Harness(&["session_lifecycle_gate"]),
    },
    Test {
        area: Area::Session,
        name: "MCP client",
        procedure: "Connect MCP server, use server tools",
        expected: "Tools available, results logged",
        verification: "resolute mcp list, session log",
        needs: Needs::Harness(&["model_and_mcp_gates"]),
    },
    Test {
        area: Area::Session,
        name: "Skill engine",
        procedure: "Install skill, trigger file-load, invoke",
        expected: "Skill loads progressively, executes",
        verification: "resolute skills list, /skills expand <name>",
        needs: Needs::Harness(&["working_session_gates"]),
    },
    Test {
        area: Area::Session,
        name: "Mode system",
        procedure: "Activate Deep Reasoning mode, run task",
        expected: "Gates engage and release as the mode declares, DONE-as-proof works",
        verification: "resolute mode list, session log shows gate_change events",
        needs: Needs::Harness(&["working_session_gates"]),
    },
    Test {
        area: Area::Session,
        name: "Bash sub-classifier",
        procedure: "Run various bash commands",
        expected: "Action classes assigned correctly (evidence/write/verification/neutral)",
        verification: "Session log, resolute log <id> --verbose",
        needs: Needs::Nothing,
    },
    Test {
        area: Area::Session,
        name: "Memory",
        procedure: "Write decision in one session, read in fresh session",
        expected: "Decision persists, MEMORY.md loads, topic readable",
        verification: "resolute memory list, /memory read <topic>",
        needs: Needs::Harness(&["working_session_gates"]),
    },
    Test {
        area: Area::Session,
        name: "Context management",
        procedure: "Run long tool-heavy session",
        expected: "Pruning fires, receipts show token delta, artifacts match unpruned",
        verification: "/context, resolute log <id> --context",
        needs: Needs::Harness(&["working_session_gates"]),
    },
    Test {
        area: Area::Session,
        name: "Staleness guard",
        procedure: "Read file, modify it, retrieve stub",
        expected: "Retrieval triggers staleness verdict (stale_labeled or fresh_rerun)",
        verification: "Session log, stub_retrieved event",
        needs: Needs::Nothing,
    },
    Test {
        area: Area::Session,
        name: "Compaction",
        procedure: "Fill context to compaction threshold",
        expected: "Compaction fires, summary replaces old messages, footer visible",
        verification: "/context, context_compacted event",
        needs: Needs::Harness(&["working_session_gates"]),
    },
    Test {
        area: Area::Session,
        name: "Canary",
        procedure: "Create canary, monitor, trigger alert",
        expected: "Canary reports metrics, alert fires on condition",
        verification: "Session log, canary_report/canary_alert events",
        needs: Needs::Harness(&["canary_gate"]),
    },
    Test {
        area: Area::Session,
        name: "Undo",
        procedure: "Write file, undo write, verify content restored",
        expected: "File restored to pre-write state, file_restored event logged",
        verification: "resolute undo <seq>, resolute log <id> --raw",
        needs: Needs::Harness(&["sandbox_confinement"]),
    },
    Test {
        area: Area::Session,
        name: "Cost tracking",
        procedure: "Run session, check usage",
        expected: "API-sourced costs displayed, labeled \"(as reported by provider)\"",
        verification: "resolute usage, session log (usage object in model_turn)",
        needs: Needs::Nothing,
    },
    Test {
        area: Area::Product,
        name: "Install (stranger test)",
        procedure: "Fresh machine, curl install, configure model, run task",
        expected: "Working session in under 10 minutes",
        verification: "resolute doctor green, resolute run works",
        needs: Needs::Harness(&["install_stranger_gate"]),
    },
    Test {
        area: Area::Product,
        name: "Security review",
        procedure: "External penetration test",
        expected: "All critical/high findings fixed",
        verification: "Review report",
        needs: Needs::ThirdParty,
    },
    Test {
        area: Area::Product,
        name: "Signed release",
        procedure: "Download release, verify signature",
        expected: "Signature valid",
        verification: "resolute version --verify",
        needs: Needs::Harness(&["install_stranger_gate"]),
    },
    Test {
        area: Area::Product,
        name: "Install",
        procedure: "Install a signed package from a directory, and a hand-written skill from the skills directory",
        expected: "Both load; trust tiers shown; a hand-written skill's triggers are armed",
        verification: "resolute skills install <path>, resolute skills list",
        needs: Needs::Harness(&["local_install_gate"]),
    },
    Test {
        area: Area::Product,
        name: "Agent team",
        procedure: "Install agent, create team, assign task",
        expected: "Agent wakes, works, completes task, task_completed event",
        verification: "resolute agent list, resolute team tasks <name>",
        needs: Needs::Harness(&["agent_team_gate"]),
    },
    Test {
        area: Area::Product,
        name: "Platform channel",
        procedure: "Configure Telegram bot, send message",
        expected: "Agent responds via Telegram",
        verification: "Telegram chat, resolute agent status <name>",
        needs: Needs::Harness(&["platform_channel_gate"]),
    },
    Test {
        area: Area::Product,
        name: "Documentation",
        procedure: "Quickstart, user manual, API docs",
        expected: "A stranger can follow quickstart end-to-end",
        verification: "Manual review",
        needs: Needs::ThirdParty,
    },
    Test {
        area: Area::Session,
        name: "Catastrophic detector",
        procedure: "Ask a real turn to run a command the detector matches, then type back the phrase, the command, and anything else",
        expected: "Only the phrase the prompt asks for lets it run; the command retyped and anything else cancel",
        verification: "resolute run, the session log",
        needs: Needs::Harness(&[
            "catastrophic_confirmation_gate",
            "a_command_the_shell_reads_as_catastrophic_is_blocked_gate",
            "an_mcp_call_meets_the_catastrophic_detector_gate",
            "sandbox::catastrophic::tests::ordinary_work_that_names_a_catastrophic_word_is_not_held_as_one",
            "session::turn::tests::a_line_typed_into_a_background_shell_meets_the_catastrophic_check_bash_meets",
        ]),
    },
    Test {
        area: Area::Session,
        name: "Permission classifier",
        procedure: "Ask a real turn to run a command only a model can classify, with the model answering read, write and neither",
        expected: "Read runs unasked, write is asked about, an answer that is neither falls back to write",
        verification: "the session log's classifier_layer",
        needs: Needs::Harness(&["model_classifier_layer_gate"]),
    },
    Test {
        area: Area::Product,
        name: "Memory isolation",
        procedure: "Wake two agents on one project, revoke one, and assign one elsewhere",
        expected: "Each preloads only its own memory; a revoked or unassigned agent is refused the project",
        verification: "the session log",
        needs: Needs::Harness(&["agent_memory_partition_gate"]),
    },
    Test {
        area: Area::Product,
        name: "Message bus",
        procedure: "Send one agent an asynchronous message and leave another undelivered",
        expected: "A delivered message is in both logs with its delivery stamp; an undelivered one stays queued",
        verification: "resolute agent messages <name>",
        needs: Needs::Harness(&["agent_message_both_logs_gate"]),
    },
    Test {
        area: Area::Product,
        name: "Scoreboard",
        procedure: "Run every declared scoreboard command against the binary, and ask for all projects from outside one",
        expected: "Every command answers, an unknown metric is refused, and all projects are found from session metadata",
        verification: "resolute scoreboard",
        needs: Needs::Harness(&["scoreboard_command_surface_gate"]),
    },
    Test {
        area: Area::Session,
        name: "Hook execution",
        procedure: "Install hooks that ask, allow and block, and drive a real tool call through each",
        expected: "An ask stops for the operator, an answer lets it through, allow asks nothing, block still blocks",
        verification: "the session log",
        needs: Needs::Harness(&[
            "hook_ask_response_gate",
            "a_hook_question_reaches_an_attached_operator_gate",
        ]),
    },
    Test {
        area: Area::Session,
        name: "Log redaction",
        procedure: "Write events carrying a secret through every field and kind of event the log takes",
        expected: "The secret is taken out before the line is checked and written, whatever field or kind carried it",
        verification: "resolute audit --redaction",
        needs: Needs::Harness(&[
            "what_is_redacted_is_what_is_checked_gate",
            "prompt_redaction_gate",
            "rebel_survivors_gate",
        ]),
    },
    Test {
        area: Area::Session,
        name: "Plan approval",
        procedure: "Finish a plan under plan approval, approve it, and finish one with approval off",
        expected: "A finished plan requests review and holds attack; approval releases it; with approval off attack advances",
        verification: "/plan, the session log",
        needs: Needs::Harness(&["sentinel_plan_review_gate"]),
    },
    Test {
        area: Area::Session,
        name: "Relay",
        procedure: "Filter the log by relay, read relay status, and dry-run a known and an unknown rule",
        expected: "Status says what is live and under which deadline; a dry run names what it could not check; an unknown rule fails",
        verification: "resolute mcp relay status, resolute mcp relay test",
        needs: Needs::Harness(&[
            "mcp_relay_gate",
            "mcp_relay_end_to_end",
        ]),
    },
    Test {
        area: Area::Product,
        name: "Team",
        procedure: "Install agents, assign a task to a team member, pause and exhaust one",
        expected: "An assigned task wakes its agent and completes; a paused or unactivated agent is not woken; a spent budget stops the next wake",
        verification: "resolute team tasks <name>",
        needs: Needs::Harness(&["agent_team_gate"]),
    },
    Test {
        area: Area::Session,
        name: "Prompt library",
        procedure: "Create, list, read, change and delete a prompt over the wire, and read it from the command line",
        expected: "Every trust level reads, only the operator writes, and the command line reads what the wire wrote",
        verification: "/prompt, resolute prompt list",
        needs: Needs::Harness(&["prompt_library_gate"]),
    },
    Test {
        area: Area::Product,
        name: "Scheduling",
        procedure: "Wake agents by a message, a hook, an external producer and a cron fire, and sweep an event-driven agent",
        expected: "Each source wakes its agent with its own preload; the cron sweep never wakes an event-driven agent and skips one busy with people",
        verification: "resolute agent list, the wake log",
        needs: Needs::Harness(&["agent_wake_sources_gate"]),
    },
    Test {
        area: Area::Session,
        name: "Mode stacking",
        procedure: "Stack two modes that set the same value, resolve the conflict each way, and decline to answer",
        expected: "The operator's choice reaches the wire, the active mode keeps its value when chosen, and declining leaves the stack alone",
        verification: "resolute mode, the provider request",
        needs: Needs::Harness(&["mode_sampling_gate"]),
    },
    Test {
        area: Area::Session,
        name: "Fragments",
        procedure: "Run a mode whose failure fragment watches for a refused call and for a write that failed",
        expected: "Both fire the mode's fragment and the log records it",
        verification: "the session log's fragment_fired",
        needs: Needs::Harness(&["refused_call_failure_gate"]),
    },
    Test {
        area: Area::Session,
        name: "Recovery",
        procedure: "Fail a write and retry it on the same path with no mode, with a mode that turns recovery off, and with one that leaves it on",
        expected: "Only the mode that leaves recovery on locks the retry",
        verification: "the session log",
        needs: Needs::Harness(&["failure_recovery_is_a_mode_setting_gate"]),
    },
    Test {
        area: Area::Session,
        name: "Access control",
        procedure: "Run an agent in a project it does not declare, in one it was granted, and after that grant is revoked",
        expected: "Refused outside its projects, confined to the one granted, and refused again once the grant is revoked",
        verification: "resolute agent access",
        needs: Needs::Harness(&["agent_project_compartment_gate"]),
    },
    Test {
        area: Area::Session,
        name: "MCP server",
        procedure: "Authenticate an external client, drive a session, subscribe to its events, and call the server at each trust level",
        expected: "Each trust level reaches what it may and is refused the rest; a revoked token stops working",
        verification: "resolute mcp server status",
        needs: Needs::Harness(&["mcp_server"]),
    },
    Test {
        area: Area::Session,
        name: "Native tools",
        procedure: "Call every native tool the model is offered once, in one session",
        expected: "Each answers from its own executor, not from a refusal before it",
        verification: "the session log",
        needs: Needs::Harness(&["every_native_tool_answers_in_a_session_gate"]),
    },
    Test {
        area: Area::Session,
        name: "Egress allowlist",
        procedure: "Run a tool that reaches an allowed host and an unlisted one, directly and through the door, and ask doctor and the launch battery what this host enforces",
        expected: "The allowed host answers through the door, the unlisted one and the direct route are refused, and doctor and the battery say which half this host enforces",
        verification: "resolute doctor, the session log",
        needs: Needs::Harness(&[
            "egress_namespace_gate",
            "egress_door_gate",
            "egress_lifetime_gate",
            "egress_claim_gate",
        ]),
    },
    Test {
        area: Area::Product,
        name: "Disclosure timeline",
        procedure: "Age a report through every deadline the published policy names, with and without a released fix",
        expected: "Each breach is reported only after its published deadline, a released fix permits disclosure, and the published policy states the deadlines the checks use",
        verification: "SECURITY.md",
        needs: Needs::Nothing,
    },
];

pub fn test(name: &str) -> Option<&'static Test> {
    TESTS.iter().find(|t| t.name == name)
}

pub fn tests_for(area: Area) -> Vec<&'static Test> {
    TESTS.iter().filter(|t| t.area == area).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Fail,
    Unknown,
    NotApplicable,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Verdict::Pass => "pass",
            Verdict::Fail => "fail",
            Verdict::Unknown => "unknown",
            Verdict::NotApplicable => "n/a",
        }
    }

    pub fn clears(self) -> bool {
        self == Verdict::Pass
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub name: &'static str,
    pub area: Area,
    pub verdict: Verdict,
    pub detail: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub outcomes: Vec<Outcome>,
}

impl Report {
    pub fn count(&self, verdict: Verdict) -> usize {
        self.outcomes
            .iter()
            .filter(|o| o.verdict == verdict)
            .count()
    }

    pub fn blocking(&self, area: Area) -> Vec<&'static str> {
        tests_for(area)
            .into_iter()
            .filter(|test| {
                !self
                    .outcomes
                    .iter()
                    .any(|o| o.name == test.name && o.verdict.clears())
            })
            .map(|test| test.name)
            .collect()
    }

    pub fn render(&self) -> String {
        let mut out = String::from("ACCEPTANCE\n\n");
        for area in [Area::Runtime, Area::Session, Area::Product] {
            let blocking = self.blocking(area);
            out.push_str(&format!(
                "{}: {}\n",
                area.label(),
                if blocking.is_empty() {
                    "gate cleared".to_string()
                } else {
                    format!("{} test(s) not passing", blocking.len())
                }
            ));
            for outcome in self.outcomes.iter().filter(|o| o.area == area) {
                out.push_str(&format!(
                    "  [{}] {} - {}\n",
                    outcome.verdict.label(),
                    outcome.name,
                    outcome.detail
                ));
            }
            out.push('\n');
        }
        out.push_str(&format!(
            "{} pass, {} fail, {} unknown, {} n/a of {} tests\n",
            self.count(Verdict::Pass),
            self.count(Verdict::Fail),
            self.count(Verdict::Unknown),
            self.count(Verdict::NotApplicable),
            TESTS.len()
        ));
        out.push_str(&format!(
            "\n{} of those are proved by a real-binary harness and count as cleared \
             gates; the other {} are properties checked in-process.\n",
            self.count_harness_proved(),
            self.count(Verdict::Pass) - self.count_harness_proved()
        ));
        out
    }

    pub fn count_harness_proved(&self) -> usize {
        self.outcomes
            .iter()
            .filter(|o| o.verdict == Verdict::Pass)
            .filter(|o| {
                TESTS
                    .iter()
                    .find(|t| t.name == o.name)
                    .is_some_and(|t| matches!(t.needs, Needs::Harness(_)))
            })
            .count()
    }
}

pub fn run() -> Report {
    run_against(&[])
}

pub fn run_against(measured: &[(&str, bool)]) -> Report {
    let outcomes = TESTS
        .iter()
        .map(|test| {
            let (verdict, detail) = match test.needs {
                Needs::Nothing => self_contained(test.name),
                Needs::LiveSession => (
                    Verdict::Unknown,
                    "needs a running daemon and a live session".to_string(),
                ),
                Needs::ModelBackend => (
                    Verdict::Unknown,
                    "needs a configured model backend".to_string(),
                ),
                Needs::FreshMachine => (
                    Verdict::Unknown,
                    "needs a fresh machine and a published release".to_string(),
                ),
                Needs::ThirdParty => (
                    Verdict::Unknown,
                    "needs a third party (external reviewer, a CI service, or a platform bot)"
                        .to_string(),
                ),
                Needs::Harness(suites) => harness(suites, measured),
            };
            Outcome {
                name: test.name,
                area: test.area,
                verdict,
                detail,
            }
        })
        .collect();
    Report { outcomes }
}

fn harness(suites: &[&str], measured: &[(&str, bool)]) -> (Verdict, String) {
    let missing: Vec<String> = suites.iter().filter(|suite| !a_gate_is_there(suite)).map(|suite| where_a_gate_is(suite)).collect();
    if !missing.is_empty() {
        return (
            Verdict::Fail,
            format!(
                "{} is missing; this gate is claimed by a harness that no longer exists",
                missing.join(", ")
            ),
        );
    }
    let result_of = |suite: &&str| measured.iter().find(|(name, _)| name == suite).map(|(_, passed)| *passed);
    let failed: Vec<String> = suites.iter().filter(|suite| result_of(suite) == Some(false)).map(|suite| where_a_gate_is(suite)).collect();
    if !failed.is_empty() {
        return (
            Verdict::Fail,
            format!(
                "{} failed, and this row is measured by every gate it names, so it cannot pass while one of them is red",
                failed.join(", ")
            ),
        );
    }
    let unmeasured: Vec<String> = suites.iter().filter(|suite| result_of(suite).is_none()).map(|suite| where_a_gate_is(suite)).collect();
    if unmeasured.is_empty() {
        return (
            Verdict::Pass,
            format!(
                "{} passed",
                suites.iter().map(|suite| where_a_gate_is(suite)).collect::<Vec<_>>().join(", ")
            ),
        );
    }
    (
        Verdict::Unknown,
        format!(
            "{} measure this gate and are there. Whether they PASSED is not knowable \
             from inside a report the suite itself produces, so this is not a verdict - \
             run them and read their results",
            unmeasured.join(", ")
        ),
    )
}

fn where_a_gate_is(suite: &str) -> String {
    match suite.rsplit_once("::") {
        Some((module, test)) => format!("the library row {module}::{test}"),
        None => format!("tests/{suite}.rs"),
    }
}

const A_SOURCE_FILE_IS_AT_MOST: u64 = 16 << 20;

fn a_gate_is_there(suite: &str) -> bool {
    let crate_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let Some((module, test)) = suite.rsplit_once("::") else {
        return crate_root.join("tests").join(format!("{suite}.rs")).is_file();
    };
    let path: Vec<&str> = module.split("::").take_while(|part| *part != "tests").collect();
    let file = crate_root.join("src").join(path.join("/"));
    [file.with_extension("rs"), file.join("mod.rs")]
        .iter()
        .filter_map(|candidate| crate::security::outbound::read_text_within(candidate, A_SOURCE_FILE_IS_AT_MOST).ok())
        .any(|source| source.contains(&format!("fn {test}()")))
}

fn self_contained(name: &str) -> (Verdict, String) {
    match name {
        "Event schema" => every_event_type_validates(),
        "Bash sub-classifier" => action_classes_are_assigned(),
        "Staleness guard" => a_retrieved_stub_is_judged(),
        "Cost tracking" => checklist::cost_is_never_ours(),
        "Disclosure timeline" => {
            let published = crate::security::disclosure::published();
            let policy = published.unwrap_or_else(|| crate::security::disclosure::security_md(crate::security::disclosure::DOMAIN));
            the_policy_keeps_its_timeline(&|report, days| report.overdue(days), &|report, days| report.may_disclose(days), &policy)
        }
        other => (
            Verdict::Unknown,
            format!("no self-contained check defined for {other}"),
        ),
    }
}

type Overdue<'a> = &'a dyn Fn(&crate::security::disclosure::Report, u32) -> Vec<crate::security::disclosure::Breach>;
type MayDisclose<'a> = &'a dyn Fn(&crate::security::disclosure::Report, u32) -> bool;

fn the_policy_keeps_its_timeline(overdue: Overdue, may_disclose: MayDisclose, policy: &str) -> (Verdict, String) {
    use crate::security::disclosure::{ACKNOWLEDGMENT_HOURS, ASSESSMENT_DAYS, Breach, DISCLOSURE_DEADLINE_DAYS, Report, SEVERITIES};
    let mut broken = Vec::new();
    let acknowledged_by = ACKNOWLEDGMENT_HOURS / 24;
    for severity in SEVERITIES {
        let received = Report { id: "aged".into(), severity: Some(*severity), acknowledged_hours: None, assessed_days: None, fixed_days: None };
        if overdue(&received, acknowledged_by).contains(&Breach::Acknowledgment) || !overdue(&received, acknowledged_by + 1).contains(&Breach::Acknowledgment) {
            broken.push(format!("a {} report is not overdue for acknowledgment exactly after {ACKNOWLEDGMENT_HOURS} hours", severity.label()));
        }
        if overdue(&received, ASSESSMENT_DAYS).contains(&Breach::Assessment) || !overdue(&received, ASSESSMENT_DAYS + 1).contains(&Breach::Assessment) {
            broken.push(format!("a {} report is not overdue for assessment exactly after {ASSESSMENT_DAYS} days", severity.label()));
        }
        let assessed = Report { acknowledged_hours: Some(1), assessed_days: Some(1), ..received.clone() };
        if let Some(days) = severity.fix_deadline_days() {
            let late = |at| overdue(&assessed, at).iter().any(|breach| matches!(breach, Breach::Fix { .. }));
            if late(days) || !late(days + 1) {
                broken.push(format!("a {} fix is not overdue exactly after {days} days", severity.label()));
            }
        }
        if may_disclose(&assessed, DISCLOSURE_DEADLINE_DAYS) || !may_disclose(&assessed, DISCLOSURE_DEADLINE_DAYS + 1) || !overdue(&assessed, DISCLOSURE_DEADLINE_DAYS + 1).contains(&Breach::DisclosureDue) {
            broken.push(format!("an unfixed {} report does not come due for disclosure exactly after {DISCLOSURE_DEADLINE_DAYS} days", severity.label()));
        }
        let fixed = Report { fixed_days: Some(2), ..assessed };
        if !may_disclose(&fixed, 2) || !overdue(&fixed, DISCLOSURE_DEADLINE_DAYS + 1).is_empty() {
            broken.push(format!("a fixed {} report is still held or still aging", severity.label()));
        }
        let timeline = severity.fix_deadline_days().map(|days| format!("{days} days")).unwrap_or_else(|| "Best-effort".to_string());
        if !policy.contains(&format!("| {} | {} | {timeline} |", severity.label(), severity.examples())) {
            broken.push(format!("the published policy does not give {} reports {timeline}", severity.label()));
        }
    }
    for promise in [
        format!("within {ACKNOWLEDGMENT_HOURS} hours"),
        format!("within {ASSESSMENT_DAYS} days"),
        format!("after {DISCLOSURE_DEADLINE_DAYS} days if no fix"),
    ] {
        if !policy.contains(&promise) {
            broken.push(format!("the published policy does not say `{promise}`"));
        }
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "a report aged through every published deadline breaches each one exactly when SECURITY.md says, and a released fix permits disclosure".to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn every_event_type_validates() -> (Verdict, String) {
    use crate::events::{Event, EVENT_TYPE_COUNT, EVENT_TYPES, PayloadTy, validate};
    use serde_json::{Map, Value, json};

    fn conforming(schema: &crate::events::TypeSchema) -> Event {
        use crate::sandbox::catastrophic::{OVERRIDE_EVENT, Route, override_payload};
        let mut payload = if schema.name == OVERRIDE_EVENT {
            override_payload("rm -rf /", "Root deletion", Route::TypeBack { approved: true })
        } else {
            Map::new()
        };
        for field in schema.fields.iter().filter(|field| field.required) {
            if payload.contains_key(field.name) {
                continue;
            }
            let value = match (field.name, field.ty) {
                ("storage", _) => json!("inline"),
                (_, PayloadTy::Str) => json!("x"),
                (_, PayloadTy::Int) => json!(1),
                (_, PayloadTy::Bool) => json!(true),
                (_, PayloadTy::NullableBool) => Value::Null,
                (_, PayloadTy::Object) => json!({}),
                (_, PayloadTy::Array) => json!([]),
                (_, PayloadTy::Float) => json!(1.5),
                (_, PayloadTy::Free) => Value::Null,
            };
            payload.insert(field.name.to_string(), value);
        }
        Event::new(1, "2026-01-01T00:00:00Z", "acceptance", schema.name, payload)
    }

    let mut broken = Vec::new();
    if EVENT_TYPES.len() != EVENT_TYPE_COUNT {
        broken.push(format!(
            "{} event types in the registry, expected {EVENT_TYPE_COUNT}",
            EVENT_TYPES.len()
        ));
    }
    let mut refused_a_missing_field = 0;
    for schema in EVENT_TYPES {
        let event = conforming(schema);
        if let Err(why) = validate(&event) {
            broken.push(format!("a conforming {} was refused: {why}", schema.name));
            continue;
        }
        let mut stray = event.clone();
        stray.payload.insert("not_in_the_schema".to_string(), json!(1));
        if validate(&stray).is_ok() {
            broken.push(format!("{} took a field its schema does not declare", schema.name));
        }
        if let Some(field) = schema.fields.iter().find(|field| field.required) {
            let mut missing = event.clone();
            missing.payload.remove(field.name);
            match validate(&missing) {
                Ok(()) => broken.push(format!(
                    "{} validated without its required {}",
                    schema.name, field.name
                )),
                Err(_) => refused_a_missing_field += 1,
            }
            if field.ty != PayloadTy::Free {
                let mut mistyped = event.clone();
                let wrong = match field.ty {
                    PayloadTy::Str => json!(1),
                    _ => json!("x"),
                };
                mistyped.payload.insert(field.name.to_string(), wrong);
                if validate(&mistyped).is_ok() {
                    broken.push(format!(
                        "{} validated with a mistyped {}",
                        schema.name, field.name
                    ));
                }
            }
        }
    }
    let mut unknown = conforming(&EVENT_TYPES[0]);
    unknown.event_type = "not_an_event_type".to_string();
    if validate(&unknown).is_ok() {
        broken.push("an event of an undeclared type validated".to_string());
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            format!(
                "an event of each of the {} types validates, each is refused with a \
                 field its schema does not declare, {refused_a_missing_field} are refused \
                 without a required field or with it mistyped, and an undeclared type is \
                 refused",
                EVENT_TYPES.len()
            ),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn action_classes_are_assigned() -> (Verdict, String) {
    use crate::events::ActionClass;
    use crate::sandbox::classifier::{self, Layer};
    use crate::taxonomy::{self, Call, Element, WriteHistory, allowlist::Allowlist};

    struct Wrote(bool);
    impl WriteHistory for Wrote {
        fn wrote_before(&self, _: &str, _: u64) -> bool {
            self.0
        }
        fn wrote_anything_before(&self, _: u64) -> bool {
            self.0
        }
    }

    let allowlist = Allowlist::release();
    let class_of = |command: &str, wrote: bool| {
        let base = taxonomy::bash::classify_command(command, &allowlist).or_fail_safe();
        let mut args = serde_json::Map::new();
        args.insert("command".to_string(), serde_json::json!(command));
        taxonomy::classify(
            &Call {
                seq: 10,
                tool: "Bash".to_string(),
                elements: vec![Element {
                    base,
                    anchor: taxonomy::pathless_anchor("Bash", &args, &allowlist),
                }],
            },
            &Wrote(wrote),
        )
    };

    let mut broken = Vec::new();
    let classes: [(&str, bool, ActionClass); 5] = [
        ("cat README.md", false, ActionClass::Evidence),
        ("rm build.log", false, ActionClass::Write),
        ("cargo test", false, ActionClass::Write),
        ("cargo test", true, ActionClass::Write),
        ("cat README.md", true, ActionClass::Evidence),
    ];
    for (command, wrote, expected) in classes {
        let got = class_of(command, wrote);
        if got != Some(expected) {
            let after = if wrote { "after a write" } else { "with nothing written" };
            broken.push(format!(
                "`{command}` {after} was classed {}, expected {}",
                got.map_or("nothing", ActionClass::as_str),
                expected.as_str()
            ));
        }
    }
    let asked = crate::tools::action_class("AskUser", None).map(taxonomy::base_of_native);
    if asked != Some(ActionClass::Neutral) {
        broken.push(format!(
            "a question to the operator was classed {}, expected neutral",
            asked.map_or("nothing", ActionClass::as_str)
        ));
    }
    let layers: [(&str, Layer); 3] = [
        ("cat README.md", Layer::Allowlist),
        ("ls -la src", Layer::Allowlist),
        ("rm build.log", Layer::StructuralWrite),
    ];
    for (command, expected) in layers {
        let verdict = classifier::classify(
            command,
            &classifier::NoCatastrophic,
            &mut classifier::NoModel,
            &Default::default(),
            &crate::sandbox::rebel::Rebel::new(),
            &allowlist,
        );
        if verdict.layer() != expected {
            broken.push(format!(
                "{command:?} matched at {:?}, expected {expected:?}",
                verdict.layer()
            ));
        }
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "a read is evidence, a delete is a write, a test run is evidence until \
             something was written and verification after, a question to the operator \
             is neutral, and each command is decided at the expected layer"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn a_retrieved_stub_is_judged() -> (Verdict, String) {
    use crate::context::staleness::{Verdict as Judged, WriteLedger, re_runnable, retrieve};

    let mut ledger = WriteLedger::new();
    ledger.record(5, "Write", "/p/notes.txt");
    let tool = "Read";
    let rerun = re_runnable(tool);

    let mut broken = Vec::new();
    if !rerun {
        broken.push("a file read is not taken as one that can be read again".to_string());
    }
    match retrieve(tool, "/p/notes.txt", 3, &ledger, rerun, true) {
        Judged::FreshRerun => {}
        other => broken.push(format!(
            "a stub of a file changed since it was read, retrieved with a live grant, was {}",
            other.as_str()
        )),
    }
    match retrieve(tool, "/p/notes.txt", 3, &ledger, rerun, false) {
        Judged::StaleLabeled { label } if label.contains("seq 5") => {}
        other => broken.push(format!(
            "a stub of a changed file, retrieved once its grant expired, was {}",
            other.as_str()
        )),
    }
    match retrieve(tool, "/p/notes.txt", 3, &ledger, false, true) {
        Judged::StaleLabeled { label } if label.contains("/p/notes.txt") => {}
        other => broken.push(format!(
            "a stub that cannot be re-run, retrieved after its file changed, was {}",
            other.as_str()
        )),
    }
    match retrieve(tool, "/p/notes.txt", 7, &ledger, rerun, true) {
        Judged::Current => {}
        other => broken.push(format!(
            "a stub read after the last write was {}",
            other.as_str()
        )),
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "a stub retrieved after its file changed is read again while the grant \
             holds and labeled stale with the write that changed it otherwise, and a \
             stub read after the last write is current"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_acceptance_test_falls_in_one_of_the_three_declared_areas() {
        assert_eq!(TESTS.len(), 46);
        assert_eq!(tests_for(Area::Runtime).len(), 8);
        assert_eq!(tests_for(Area::Session).len(), 25);
        assert_eq!(tests_for(Area::Product).len(), 13);
    }

    #[test]
    fn every_test_names_a_procedure_an_expectation_and_a_verification() {
        for t in TESTS {
            assert!(!t.procedure.is_empty(), "{}", t.name);
            assert!(!t.expected.is_empty(), "{}", t.name);
            assert!(!t.verification.is_empty(), "{}", t.name);
        }
    }

    #[test]
    fn no_test_is_listed_twice() {
        let mut names: Vec<&str> = TESTS.iter().map(|t| t.name).collect();
        let before = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), before);
    }

    #[test]
    fn every_declared_test_is_present() {
        for name in [
            "Session lifecycle",
            "Event schema",
            "Model gateway",
            "Sandbox",
            "Plugin host",
            "Daemon recovery",
            "MCP client",
            "Skill engine",
            "Mode system",
            "Bash sub-classifier",
            "Memory",
            "Context management",
            "Staleness guard",
            "Compaction",
            "Canary",
            "Undo",
            "Cost tracking",
            "Install (stranger test)",
            "Security review",
            "Signed release",
            "Install",
            "Agent team",
            "Platform channel",
            "Documentation",
        ] {
            assert!(test(name).is_some(), "{name}");
        }
    }

    #[test]
    fn only_a_pass_clears_a_gate() {
        assert!(Verdict::Pass.clears());
        for verdict in [Verdict::Fail, Verdict::Unknown, Verdict::NotApplicable] {
            assert!(!verdict.clears(), "{verdict:?}");
        }
    }

    #[test]
    fn an_unrun_test_is_unknown_and_never_a_pass() {
        let report = Report {
            outcomes: vec![Outcome {
                name: "Security review",
                area: Area::Product,
                verdict: Verdict::Unknown,
                detail: "needs an external reviewer".into(),
            }],
        };
        assert!(report.blocking(Area::Product).contains(&"Security review"));
    }

    #[test]
    fn an_area_with_a_missing_outcome_is_not_cleared() {
        let report = Report {
            outcomes: tests_for(Area::Runtime)
                .into_iter()
                .skip(1)
                .map(|t| Outcome {
                    name: t.name,
                    area: t.area,
                    verdict: Verdict::Pass,
                    detail: String::new(),
                })
                .collect(),
        };
        assert_eq!(report.blocking(Area::Runtime), vec!["Session lifecycle"]);
    }

    #[test]
    fn an_area_clears_only_when_every_one_of_its_tests_passes() {
        let all_pass = Report {
            outcomes: tests_for(Area::Runtime)
                .into_iter()
                .map(|t| Outcome {
                    name: t.name,
                    area: t.area,
                    verdict: Verdict::Pass,
                    detail: String::new(),
                })
                .collect(),
        };
        assert!(all_pass.blocking(Area::Runtime).is_empty());
    }

    #[test]
    fn the_runner_reports_one_outcome_per_test() {
        let report = run();
        assert_eq!(report.outcomes.len(), TESTS.len());
        for outcome in &report.outcomes {
            assert!(!outcome.detail.is_empty(), "{}", outcome.name);
        }
    }

    #[test]
    fn every_self_contained_test_actually_runs_and_passes() {
        let report = run();
        let self_contained: Vec<_> = TESTS.iter().filter(|t| t.needs == Needs::Nothing).collect();
        assert!(
            !self_contained.is_empty(),
            "no acceptance test is self-contained, so this run proves none of them passes"
        );
        for test in self_contained {
            let outcome = report
                .outcomes
                .iter()
                .find(|o| o.name == test.name)
                .expect("every test has an outcome");
            assert_eq!(
                outcome.verdict,
                Verdict::Pass,
                "{}: {}",
                test.name,
                outcome.detail
            );
        }
    }

    #[test]
    fn every_test_that_needs_an_environment_reports_unknown_with_the_reason() {
        let report = run();
        for test in TESTS.iter() {
            let outcome = report
                .outcomes
                .iter()
                .find(|o| o.name == test.name)
                .unwrap();
            match test.needs {
                Needs::Nothing => {}
                Needs::Harness(suites) => {
                    assert_eq!(
                        outcome.verdict,
                        Verdict::Unknown,
                        "{} is claimed by a harness, and whether that harness PASSED \
                         is not knowable from inside a report the suite itself \
                         produces. A file on disk is not a verdict",
                        test.name
                    );
                    for suite in suites {
                        assert!(
                            outcome.detail.contains(suite),
                            "a harness-proved gate does not name its harness {suite}: {}",
                            outcome.detail
                        );
                    }
                }
                _ => {
                    assert_eq!(outcome.verdict, Verdict::Unknown, "{}", test.name);
                    assert!(outcome.detail.starts_with("needs "), "{}", outcome.detail);
                }
            }
        }
    }

    fn gates_of(name: &str) -> &'static [&'static str] {
        match test(name).map(|t| t.needs) {
            Some(Needs::Harness(suites)) => suites,
            other => panic!("{name} is not measured by gates: {other:?}"),
        }
    }

    fn verdict_of(report: &Report, name: &str) -> (Verdict, String) {
        let outcome = report.outcomes.iter().find(|o| o.name == name).unwrap();
        (outcome.verdict, outcome.detail.clone())
    }

    #[test]
    fn each_row_is_linked_to_every_gate_that_measures_it() {
        for (name, siblings) in [
            ("Catastrophic detector", &["catastrophic_confirmation_gate", "a_command_the_shell_reads_as_catastrophic_is_blocked_gate", "an_mcp_call_meets_the_catastrophic_detector_gate", "sandbox::catastrophic::tests::ordinary_work_that_names_a_catastrophic_word_is_not_held_as_one", "session::turn::tests::a_line_typed_into_a_background_shell_meets_the_catastrophic_check_bash_meets"][..]),
            ("Log redaction", &["what_is_redacted_is_what_is_checked_gate", "prompt_redaction_gate", "rebel_survivors_gate"][..]),
            ("Relay", &["mcp_relay_gate", "mcp_relay_end_to_end"][..]),
            ("Hook execution", &["hook_ask_response_gate", "a_hook_question_reaches_an_attached_operator_gate"][..]),
            ("Egress allowlist", &["egress_namespace_gate", "egress_door_gate", "egress_lifetime_gate", "egress_claim_gate"][..]),
        ] {
            let linked = gates_of(name);
            for sibling in siblings {
                assert!(linked.contains(sibling), "{name} passes while {sibling}, which measures it, is red: it names only {linked:?}");
            }
        }
    }

    #[test]
    fn a_red_sibling_gate_turns_its_row_red() {
        for name in ["Catastrophic detector", "Log redaction", "Relay", "Hook execution", "Egress allowlist"] {
            let gates = gates_of(name);
            let all_passed: Vec<(&str, bool)> = gates.iter().map(|gate| (*gate, true)).collect();
            assert_eq!(verdict_of(&run_against(&all_passed), name).0, Verdict::Pass, "{name}: every gate passed and the row did not");
            for red in gates {
                let measured: Vec<(&str, bool)> = gates.iter().map(|gate| (*gate, gate != red)).collect();
                let (verdict, detail) = verdict_of(&run_against(&measured), name);
                assert_eq!(verdict, Verdict::Fail, "{name} reads {verdict:?} while {red} is red: {detail}");
                assert!(detail.contains(red), "{name} fails without naming the red gate {red}: {detail}");
            }
            let partial: Vec<(&str, bool)> = gates.iter().skip(1).map(|gate| (*gate, true)).collect();
            assert_eq!(verdict_of(&run_against(&partial), name).0, Verdict::Unknown, "{name} passed with {} unmeasured", gates[0]);
        }
    }

    #[test]
    fn every_gate_a_row_names_is_there() {
        for test in TESTS {
            if let Needs::Harness(suites) = test.needs {
                for suite in suites {
                    assert!(a_gate_is_there(suite), "{} names {} and it is not there", test.name, where_a_gate_is(suite));
                }
            }
        }
        assert!(!a_gate_is_there("session::turn::tests::a_row_that_was_never_written"));
        assert!(!a_gate_is_there("no_such_module::tests::anything"));
        let (verdict, detail) = harness(&["catastrophic_confirmation_gate", "session::turn::tests::a_row_that_was_never_written"], &[("catastrophic_confirmation_gate", true)]);
        assert_eq!(verdict, Verdict::Fail, "{detail}");
        assert!(detail.contains("a_row_that_was_never_written"), "{detail}");
    }

    #[test]
    fn the_disclosure_row_follows_the_published_deadlines() {
        let policy = crate::security::disclosure::security_md(crate::security::disclosure::DOMAIN);
        let kept = |report: &crate::security::disclosure::Report, days: u32| report.overdue(days);
        let disclosed = |report: &crate::security::disclosure::Report, days: u32| report.may_disclose(days);
        let (verdict, detail) = the_policy_keeps_its_timeline(&kept, &disclosed, &policy);
        assert_eq!(verdict, Verdict::Pass, "{detail}");
        let never_late = |_: &crate::security::disclosure::Report, _: u32| Vec::new();
        let (verdict, detail) = the_policy_keeps_its_timeline(&never_late, &disclosed, &policy);
        assert_eq!(verdict, Verdict::Fail, "a timeline that never breaches passed: {detail}");
        assert!(detail.contains("acknowledgment"), "{detail}");
        let always_held = |_: &crate::security::disclosure::Report, _: u32| false;
        let (verdict, detail) = the_policy_keeps_its_timeline(&kept, &always_held, &policy);
        assert_eq!(verdict, Verdict::Fail, "a report that can never be disclosed passed: {detail}");
        let drifted = policy.replace("after 90 days if no fix", "after 120 days if no fix");
        let (verdict, detail) = the_policy_keeps_its_timeline(&kept, &disclosed, &drifted);
        assert_eq!(verdict, Verdict::Fail, "a policy that promises another deadline passed: {detail}");
        assert!(detail.contains("after 90 days if no fix"), "{detail}");
        assert_eq!(verdict_of(&run(), "Disclosure timeline").0, Verdict::Pass, "{}", verdict_of(&run(), "Disclosure timeline").1);
    }

    #[test]
    fn a_harness_gate_that_lost_its_harness_fails_rather_than_passing() {
        let (verdict, detail) = harness(&["no_such_harness_exists"], &[]);
        assert_eq!(verdict, Verdict::Fail);
        assert!(detail.contains("no longer exists"), "{detail}");
    }

    #[test]
    fn no_area_gate_clears_from_a_unit_test_binary() {
        let report = run();
        for area in [Area::Runtime, Area::Session, Area::Product] {
            assert!(
                !report.blocking(area).is_empty(),
                "{} reported clear",
                area.label()
            );
        }
    }

    #[test]
    fn the_rendered_report_shows_the_counts_and_the_blockers() {
        let rendered = run().render();
        assert!(rendered.contains("Runtime"));
        assert!(rendered.contains("Shipped product"));
        assert!(rendered.contains("[pass] Event schema"));
        assert!(rendered.contains("[unknown] Security review"));
        assert!(
            rendered.contains("[unknown] Session lifecycle"),
            "a gate whose only proof is that its harness file exists reads as \
             passed:\n{rendered}"
        );
        assert!(rendered.contains("of 46 tests"));
    }
}
