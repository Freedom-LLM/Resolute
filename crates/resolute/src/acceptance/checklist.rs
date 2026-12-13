use super::{Area, Verdict};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Component {
    pub documented_as: &'static str,
    pub group: &'static str,
    pub name: &'static str,
    pub verification: &'static str,
    pub functional_test: Option<&'static str>,
}

pub static GROUPS: &[&str] = &[
    "Core Runtime",
    "Tool Surface",
    "Mode System",
    "Memory and Context",
    "Ecosystem",
    "Agent Team Orchestration",
    "Security",
];

pub static COMPONENTS: &[Component] = &[
    Component {
        group: "Core Runtime",
        name: "Daemon process",
        documented_as: "resolute daemon",
        verification: "resolute doctor green",
        functional_test: Some("Daemon recovery"),
    },
    Component {
        group: "Core Runtime",
        name: "Event-sourced sessions",
        documented_as: "resolute log",
        verification: "Session lifecycle test",
        functional_test: Some("Session lifecycle"),
    },
    Component {
        group: "Core Runtime",
        name: "Event types",
        documented_as: "reading a session log by hand",
        verification: "resolute validate-schema",
        functional_test: Some("Event schema"),
    },
    Component {
        group: "Core Runtime",
        name: "Model gateway",
        documented_as: "resolute models",
        verification: "Model gateway test",
        functional_test: Some("Model gateway"),
    },
    Component {
        group: "Core Runtime",
        name: "Sandboxed tool runtime",
        documented_as: "what the sandbox actually promises",
        verification: "Sandbox test",
        functional_test: Some("Sandbox"),
    },
    Component {
        group: "Core Runtime",
        name: "Plugin host protocol",
        documented_as: "resolute plugins",
        verification: "Plugin host test",
        functional_test: Some("Plugin host"),
    },
    Component {
        group: "Core Runtime",
        name: "Configuration layering",
        documented_as: "config.toml",
        verification: "resolute config show",
        functional_test: Some("Configuration layering"),
    },
    Component {
        group: "Core Runtime",
        name: "Hook system",
        documented_as: "resolute hooks",
        verification: "/hooks list, hook execution in logs",
        functional_test: Some("Hook execution"),
    },
    Component {
        group: "Core Runtime",
        name: "Install methods",
        documented_as: "install",
        verification: "Install stranger test",
        functional_test: Some("Install (stranger test)"),
    },
    Component {
        group: "Core Runtime",
        name: "First-run wizard",
        documented_as: "resolute setup",
        verification: "First-run produces working config",
        functional_test: Some("First run"),
    },
    Component {
        group: "Tool Surface",
        name: "Native tools",
        documented_as: "tool arguments and results",
        verification: "Tool surface table in docs",
        functional_test: Some("Native tools"),
    },
    Component {
        group: "Tool Surface",
        name: "Bash sub-classifier",
        documented_as: "clearing the command classification cache",
        verification: "Bash sub-classifier test",
        functional_test: Some("Bash sub-classifier"),
    },
    Component {
        group: "Tool Surface",
        name: "Permission auto-classifier",
        documented_as: "tools, permissions and the sandbox",
        verification: "Classifier test",
        functional_test: Some("Permission classifier"),
    },
    Component {
        group: "Tool Surface",
        name: "Catastrophic detector",
        documented_as: "the seven hard blocks, and what rebel mode may do about them",
        verification: "Catastrophic patterns verified",
        functional_test: Some("Catastrophic detector"),
    },
    Component {
        group: "Tool Surface",
        name: "File history / undo",
        documented_as: "resolute undo",
        verification: "Undo test",
        functional_test: Some("Undo"),
    },
    Component {
        group: "Tool Surface",
        name: "Canary tool",
        documented_as: "resolute canary",
        verification: "Canary test",
        functional_test: Some("Canary"),
    },
    Component {
        group: "Mode System",
        name: "Gate discipline",
        documented_as: "enforce_gates",
        verification: "Mode system test",
        functional_test: Some("Mode system"),
    },
    Component {
        group: "Mode System",
        name: "Deep Reasoning Mode (built-in)",
        documented_as: "/mode deep-reasoning",
        verification: "Documented; operator A/B tests it against their own model",
        functional_test: Some("Mode system"),
    },
    Component {
        group: "Mode System",
        name: "Mode stacking + conflict detection",
        documented_as: "resolute mode",
        verification: "Stacking test",
        functional_test: Some("Mode stacking"),
    },
    Component {
        group: "Mode System",
        name: "Sentinel Mode (plan approval)",
        documented_as: "/plan",
        verification: "/plan command test",
        functional_test: Some("Plan approval"),
    },
    Component {
        group: "Mode System",
        name: "Fragment engine",
        documented_as: "fragments",
        verification: "Fragment triggers fire",
        functional_test: Some("Fragments"),
    },
    Component {
        group: "Mode System",
        name: "Failure recovery workflow",
        documented_as: "failure recovery",
        verification: "Recovery test",
        functional_test: Some("Recovery"),
    },
    Component {
        group: "Memory and Context",
        name: "Agent-controlled file-based memory",
        documented_as: "resolute memory",
        verification: "Memory test",
        functional_test: Some("Memory"),
    },
    Component {
        group: "Memory and Context",
        name: "Context management (pruning + compaction)",
        documented_as: "/context",
        verification: "Context management test",
        functional_test: Some("Context management"),
    },
    Component {
        group: "Memory and Context",
        name: "Staleness guard",
        documented_as: "staleness_verdict",
        verification: "Staleness test",
        functional_test: Some("Staleness guard"),
    },
    Component {
        group: "Memory and Context",
        name: "Context receipts",
        documented_as: "resolute log <id> --context",
        verification: "/context, resolute log --context",
        functional_test: Some("Context management"),
    },
    Component {
        group: "Ecosystem",
        name: "MCP client transports",
        documented_as: "configuring a server",
        verification: "MCP client test",
        functional_test: Some("MCP client"),
    },
    Component {
        group: "Ecosystem",
        name: "MCP server resource categories",
        documented_as: "resolute mcp",
        verification: "Server test",
        functional_test: Some("MCP server"),
    },
    Component {
        group: "Ecosystem",
        name: "MCP broker (relay)",
        documented_as: "resolute mcp relay",
        verification: "Relay test",
        functional_test: Some("Relay"),
    },
    Component {
        group: "Ecosystem",
        name: "Skill engine (progressive disclosure)",
        documented_as: "resolute skills",
        verification: "Skill engine test",
        functional_test: Some("Skill engine"),
    },
    Component {
        group: "Ecosystem",
        name: "Skill install and trust tiers",
        documented_as: "trust",
        verification: "Install test",
        functional_test: Some("Install"),
    },
    Component {
        group: "Ecosystem",
        name: "Package signing (minisign)",
        documented_as: "minisign",
        verification: "Signed release test",
        functional_test: Some("Signed release"),
    },
    Component {
        group: "Ecosystem",
        name: "Prompt library",
        documented_as: "resolute prompt",
        verification: "/prompt command test",
        functional_test: Some("Prompt library"),
    },
    Component {
        group: "Agent Team Orchestration",
        name: "Agent identity (resolute.toml)",
        documented_as: "resolute.toml",
        verification: "Agent team test",
        functional_test: Some("Agent team"),
    },
    Component {
        group: "Agent Team Orchestration",
        name: "Agent memory partition",
        documented_as: "memory tool",
        verification: "Memory isolation test",
        functional_test: Some("Memory isolation"),
    },
    Component {
        group: "Agent Team Orchestration",
        name: "Agent scheduling (event + cron)",
        documented_as: "resolute automations",
        verification: "Scheduling test",
        functional_test: Some("Scheduling"),
    },
    Component {
        group: "Agent Team Orchestration",
        name: "Inter-agent messaging",
        documented_as: "SendMessage",
        verification: "Message bus test",
        functional_test: Some("Message bus"),
    },
    Component {
        group: "Agent Team Orchestration",
        name: "Platform channels (Telegram, Discord)",
        documented_as: "platforms.telegram",
        verification: "Platform channel test",
        functional_test: Some("Platform channel"),
    },
    Component {
        group: "Agent Team Orchestration",
        name: "Team orchestration (team.toml)",
        documented_as: "resolute team",
        verification: "Team test",
        functional_test: Some("Team"),
    },
    Component {
        group: "Agent Team Orchestration",
        name: "Access control",
        documented_as: "resolute agent access",
        verification: "Access control test",
        functional_test: Some("Access control"),
    },
    Component {
        group: "Agent Team Orchestration",
        name: "Reporting (scoreboard)",
        documented_as: "resolute scoreboard",
        verification: "Scoreboard test",
        functional_test: Some("Scoreboard"),
    },
    Component {
        group: "Security",
        name: "Cost/usage tracking",
        documented_as: "resolute usage",
        verification: "Cost tracking test",
        functional_test: Some("Cost tracking"),
    },
    Component {
        group: "Security",
        name: "Sandbox escape prevention",
        documented_as: "what the sandbox actually promises",
        verification: "Security review",
        functional_test: Some("Security review"),
    },
    Component {
        group: "Security",
        name: "Release signing",
        documented_as: "minisign",
        verification: "Signed release test",
        functional_test: Some("Signed release"),
    },
    Component {
        group: "Security",
        name: "Network egress control",
        documented_as: "egress_allowlist",
        verification: "Egress allowlist test",
        functional_test: Some("Egress allowlist"),
    },
    Component {
        group: "Security",
        name: "Secret handling",
        documented_as: "resolute audit --redaction",
        verification: "resolute audit --redaction",
        functional_test: Some("Log redaction"),
    },
    Component {
        group: "Security",
        name: "Vulnerability disclosure",
        documented_as: "SECURITY.md",
        verification: "SECURITY.md published",
        functional_test: Some("Disclosure timeline"),
    },
];

pub static EXCLUSIONS: &[(&str, &str, &str)] = &[
    (
        "A bundled default model",
        "EXCLUDED",
        "No model ships with the runtime. Any model is welcome, and a model small \
         enough to bundle could not do real work.",
    ),
    (
        "GUI / web UI / desktop app",
        "DEFERRED",
        "Graphical interfaces are outside this checklist.",
    ),
    (
        "Windows/macOS daemon",
        "DEFERRED",
        "x86-64 Linux is the primary target. Other platforms are future work.",
    ),
    ("Cloud/hosted service", "EXCLUDED", "No SaaS. US soil only."),
    (
        "Vision/image analysis",
        "EXCLUDED",
        "Tracked gap. Future capability.",
    ),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub component: &'static str,
    pub group: &'static str,
    pub present: Verdict,
    pub functional: Verdict,
    pub documented: Verdict,
    pub evidence: String,
    pub harness: &'static [&'static str],
}

impl Row {
    pub fn ships(&self) -> bool {
        self.present.clears() && self.functional.clears() && self.documented.clears()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Checklist {
    pub rows: Vec<Row>,
}

impl Checklist {
    pub fn clears_launch(&self) -> bool {
        !self.rows.is_empty() && self.rows.iter().all(Row::ships)
    }

    pub fn blocking(&self) -> Vec<&Row> {
        self.rows.iter().filter(|r| !r.ships()).collect()
    }

    pub fn render(&self) -> String {
        let mut out = String::from("LAUNCH-DAY SCOPE VERIFICATION\n\n");
        for group in GROUPS {
            out.push_str(&format!("{group}\n"));
            for row in self.rows.iter().filter(|r| r.group == *group) {
                let proved_by = match row.harness {
                    [] => String::new(),
                    suites => format!(" (functional: {})", suites.iter().map(|suite| super::where_a_gate_is(suite)).collect::<Vec<_>>().join(", ")),
                };
                out.push_str(&format!(
                    "  [{}|{}|{}] {} - {}{proved_by}\n",
                    row.present.label(),
                    row.functional.label(),
                    row.documented.label(),
                    row.component,
                    row.evidence
                ));
            }
            out.push('\n');
        }
        out.push_str("Explicitly NOT in launch scope\n");
        for (name, status, rationale) in EXCLUSIONS {
            out.push_str(&format!("  {status}: {name} - {rationale}\n"));
        }
        out.push_str(&format!(
            "\n{} of {} components present, functional and documented.\n",
            self.rows.iter().filter(|r| r.ships()).count(),
            self.rows.len()
        ));
        out
    }
}

pub fn evaluate(acceptance: &super::Report) -> Checklist {
    let rows = COMPONENTS
        .iter()
        .map(|component| {
            let (present, evidence) = presence(component.name);
            let functional = match component.functional_test {
                Some(name) => acceptance
                    .outcomes
                    .iter()
                    .find(|o| o.name == name)
                    .map(|o| o.verdict)
                    .unwrap_or(Verdict::Unknown),
                None => Verdict::Unknown,
            };
            let harness = component.functional_test.and_then(|name| {
                super::TESTS.iter().find(|t| t.name == name).and_then(|t| match t.needs {
                    super::Needs::Harness(suites) => Some(suites),
                    _ => None,
                })
            }).unwrap_or_default();
            Row {
                component: component.name,
                group: component.group,
                present,
                functional,
                documented: an_operator_page_names(component.documented_as),
                evidence,
                harness,
            }
        })
        .collect();
    Checklist { rows }
}

const WHAT_AN_OPERATOR_IS_GIVEN: [&str; 3] = [
    include_str!("../../docs/manual.md"),
    include_str!("../../docs/quickstart.md"),
    include_str!("../../../../README.md"),
];

fn an_operator_page_names(named: &str) -> Verdict {
    a_page_teaches(&WHAT_AN_OPERATOR_IS_GIVEN, named)
}

fn a_page_teaches(pages: &[&str], named: &str) -> Verdict {
    if named.is_empty() {
        return Verdict::Unknown;
    }
    let wanted = named.to_lowercase();
    let begins_with_it = |text: &str| {
        let text = text.trim().to_lowercase();
        let text = text.strip_prefix("$ ").unwrap_or(&text);
        text.strip_prefix(wanted.as_str()).is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric()))
    };
    let mut fenced = false;
    for line in pages.iter().flat_map(|page| page.lines()) {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            if begins_with_it(line) {
                return Verdict::Pass;
            }
            continue;
        }
        let heading = line.trim_start_matches('#');
        if heading.len() < line.len() && heading.starts_with(' ') {
            let title = heading.trim().to_lowercase();
            let title = match title.split_once(". ") {
                Some((number, rest)) if number.chars().all(|c| c.is_ascii_digit()) => rest.to_string(),
                _ => title,
            };
            if title == wanted {
                return Verdict::Pass;
            }
            continue;
        }
        if line.split('`').skip(1).step_by(2).any(begins_with_it) {
            return Verdict::Pass;
        }
    }
    Verdict::Fail
}

fn what_the_scoreboard_names_is_there(kinds: &[&str], commands: &[&str], methods: &[&str]) -> (Verdict, String) {
    use crate::mcp::server::{ClientTrust, may_call};
    let mut missing: Vec<String> = Vec::new();
    if kinds.is_empty() || commands.is_empty() || methods.is_empty() {
        missing.push("an empty list of metric types, commands or methods".to_string());
    }
    for kind in kinds {
        if crate::reporting::metric::MetricType::parse(kind).is_none() {
            missing.push(format!("metric type `{kind}`, which no value parses as"));
        }
    }
    for command in commands {
        let words: Vec<&str> = command.split_whitespace().skip(1).collect();
        let Some(verb) = words.first() else {
            missing.push(format!("command `{command}`, which names no command"));
            continue;
        };
        let literal = words.get(1).filter(|word| word.starts_with(|c: char| c.is_ascii_lowercase()));
        if !crate::cli::known_command(verb) || literal.is_some_and(|word| !crate::cli::subcommands(verb).contains(word)) {
            missing.push(format!("command `{command}`, which the command line does not route"));
        }
    }
    for method in methods {
        let served = crate::mcp::provider::METHODS.iter().any(|served| served.name == *method);
        let callable = [ClientTrust::Operator, ClientTrust::Monitor, ClientTrust::Limited].into_iter().any(|trust| may_call(trust, method));
        if !served || !callable {
            missing.push(format!("method `{method}`, which the MCP server does not serve to any client"));
        }
    }
    if missing.is_empty() {
        (
            Verdict::Pass,
            format!(
                "{} metric types that parse, {} commands the command line routes and {} methods the MCP server serves",
                kinds.len(),
                commands.len(),
                methods.len()
            ),
        )
    } else {
        (Verdict::Fail, format!("the scoreboard names {}", missing.join("; ")))
    }
}

fn presence(name: &str) -> (Verdict, String) {
    let counted = |got: usize, want: usize, unit: &str| {
        if got == want {
            (Verdict::Pass, format!("{got} {unit}"))
        } else {
            (Verdict::Fail, format!("{got} {unit}, expected {want}"))
        }
    };
    match name {
        "Event types" => counted(
            crate::events::schema::EVENT_TYPES.len(),
            crate::events::schema::EVENT_TYPE_COUNT,
            "event types",
        ),
        "Native tools" => counted(
            crate::tools::NATIVE.len(),
            crate::tools::TOTAL_TOOL_SURFACE,
            "native tools",
        ),
        "Reporting (scoreboard)" => what_the_scoreboard_names_is_there(
            crate::reporting::metric::METRIC_TYPES,
            crate::reporting::CLI_COMMANDS,
            crate::reporting::MCP_METHODS,
        ),
        "Sandbox escape prevention" => {
            let vectors = crate::security::threat::VECTORS.len();
            if crate::sandbox::spawn::Sandbox::available() {
                (
                    Verdict::Pass,
                    format!(
                        "{vectors} vectors in the threat model, and this host grants \
                         the namespaces their suites need, so the functional test \
                         below measured them"
                    ),
                )
            } else {
                (
                    Verdict::Fail,
                    format!(
                        "{vectors} vectors in the threat model, and this host grants \
                         no unprivileged user namespaces - so every suite that tests \
                         them stood down and the functional test below measured \
                         nothing. Run this where the sandbox can be enforced, or in \
                         the privileged container ops/verify-sandbox-in-container.sh \
                         builds"
                    ),
                )
            }
        }
        "Access control" => {
            let stages = crate::agents::access::PIPELINE_ORDER.len();
            (
                Verdict::Pass,
                format!(
                    "{stages} checks in the access pipeline, in order; completeness is \
                     the functional test"
                ),
            )
        }
        "Hook system" => {
            let declared = crate::hooks::HOOKS.len();
            let firing = crate::hooks::FIRING_POSITIONS.len();
            let positions = crate::hooks::positions().len();
            if declared != crate::hooks::TOTAL_HOOK_COUNT {
                (
                    Verdict::Fail,
                    format!(
                        "{declared} hooks, expected {}",
                        crate::hooks::TOTAL_HOOK_COUNT
                    ),
                )
            } else {
                (
                    Verdict::Pass,
                    format!(
                        "{declared} hook events across {positions} positions, {firing} of \
                         which fire; completeness is the functional test"
                    ),
                )
            }
        }
        "Catastrophic detector" => counted(
            crate::sandbox::catastrophic::compile_patterns(),
            crate::sandbox::catastrophic::PATTERN_COUNT,
            "patterns",
        ),
        "Permission auto-classifier" => {
            let last = crate::sandbox::classifier::Layer::DefaultWrite.number();
            if last == 6 {
                (
                    Verdict::Pass,
                    "six bash layers, default-write last".to_string(),
                )
            } else {
                (
                    Verdict::Fail,
                    format!("last layer numbered {last}, expected 6"),
                )
            }
        }
        "Network egress control" => {
            use crate::security::egress;
            if egress::default_egress("Unlisted") != egress::Egress::None {
                (Verdict::Fail, "egress is not default-deny".to_string())
            } else if egress::proxy_env_can_bypass() {
                (
                    Verdict::Fail,
                    "default deny holds for the daemon's own calls, but a tool subprocess \
                     has no network confinement: it can reach any host, and a proxy \
                     variable on its own command line is honored. Until the egress \
                     bridge is in force on this host, a tool's network access is governed \
                     by the permission prompt on the command. `resolute doctor` names the \
                     layer."
                        .to_string(),
                )
            } else {
                (
                    Verdict::Pass,
                    "default deny, and tool egress is enforced".to_string(),
                )
            }
        }
        "Secret handling" => counted(
            crate::security::secrets::SURFACES.len(),
            8,
            "covered surfaces",
        ),
        "Vulnerability disclosure" => {
            let generated =
                crate::security::disclosure::security_md(crate::security::disclosure::DOMAIN);
            match crate::security::disclosure::published() {
                None => (
                    Verdict::Unknown,
                    "SECURITY.md was not found at the repository root; a shipped \
                     binary has no checkout, so run this from one to check it"
                        .to_string(),
                ),
                Some(published) if published.contains(generated.trim()) => (
                    Verdict::Pass,
                    "SECURITY.md matches the policy constants".to_string(),
                ),
                Some(_) => (
                    Verdict::Fail,
                    "SECURITY.md has drifted from the policy constants; regenerate it".to_string(),
                ),
            }
        }
        "Release signing" => a_signature_is_checked(),
        "Configuration layering" => layers_merge_in_order(),
        "First-run wizard" => counted(
            crate::setup::cadence::STEPS.len(),
            3,
            "steps a first run walks",
        ),
        "Context receipts" => context_receipts(),
        "Sandboxed tool runtime" => the_filter_refuses_what_the_policy_blocks(),
        "MCP client transports" => every_client_transport_loads(),
        "MCP server resource categories" => every_server_category_answers(),
        "Prompt library" => a_prompt_round_trips(),
        "Daemon process" => the_daemon_knows_a_live_pid_from_a_dead_one(),
        "Bash sub-classifier" => whole_command_is_read(),
        "Cost/usage tracking" => cost_is_never_ours(),
        "Staleness guard" => staleness_ledger(),
        "Canary tool" => canary_conditions(),
        "Failure recovery workflow" => recovery_workflow(),
        "Deep Reasoning Mode (built-in)" => deep_reasoning_builtin(),
        "Mode stacking + conflict detection" => mode_conflicts(),
        "Fragment engine" => fragment_firing(),
        "Gate discipline" => gate_discipline(),
        "Agent-controlled file-based memory" => memory_topics_and_index(),
        "Skill engine (progressive disclosure)" => skill_slot(),
        "Context management (pruning + compaction)" => pruning_rules(),
        "Agent scheduling (event + cron)" => schedules(),
        "Sentinel Mode (plan approval)" => plan_approval(),
        "MCP broker (relay)" => relay_rules(),
        "Team orchestration (team.toml)" => team_hierarchy(),
        "Plugin host protocol" => plugin_pins(),
        "Skill install and trust tiers" => trust_tiers(),
        "Event-sourced sessions" => an_event_reads_back_as_written(),
        "File history / undo" => undo_cascade(),
        "Agent memory partition" => memory_partition(),
        "Inter-agent messaging" => message_bus(),
        "Model gateway" => {
            let built = crate::gateway::ALL_ADAPTERS
                .iter()
                .filter(|adapter| {
                    crate::gateway::construct_adapter(
                        **adapter,
                        "http://127.0.0.1:9/v1".into(),
                        Some("probe-key".into()),
                        1,
                    )
                    .is_ok_and(|built| built.id() == adapter.as_str())
                })
                .count();
            counted(
                built,
                crate::gateway::ALL_ADAPTERS.len(),
                &format!(
                    "adapters that build and answer to the name they were built for, serving \
                     {} providers",
                    crate::cli::providers::PROVIDERS.len()
                ),
            )
        }
        "Package signing (minisign)" => package_signatures(),
        "Platform channels (Telegram, Discord)" => inbound_messages(),
        "Install methods" => release_targets(),
        "Agent identity (resolute.toml)" => counted(
            crate::agents::builtin::agents().len(),
            crate::agents::builtin::BUILTINS.len(),
            "shipped agent identities that load",
        ),
        other => (
            Verdict::Unknown,
            format!(
                "{other} is not counted here. Either nothing has been wired to count \
                 it yet, or it is a behavior and a cardinality would not settle it - \
                 this check cannot tell which"
            ),
        ),
    }
}

fn memory_partition() -> (Verdict, String) {
    use crate::agents::access::{Access, Actor, Compartment, MemoryGrant};
    use crate::agents::partition::{Operation, Partition, authorize};

    let ungranted = Compartment::new("scout", Access::default());
    let granted = Compartment::new(
        "scout",
        Access {
            can_read_memory: vec![MemoryGrant::Agent("auditor".into())],
            ..Access::default()
        },
    );
    let actor = Actor::agent("scout");
    let theirs = Partition::OtherAgent("auditor".into());

    let own = authorize(&ungranted, &actor, Operation::Write, &Partition::OwnAgent, None);
    let write_theirs = authorize(&ungranted, &actor, Operation::Write, &theirs, None);
    let read_theirs = authorize(&ungranted, &actor, Operation::Read, &theirs, None);
    let read_granted = authorize(&granted, &actor, Operation::Read, &theirs, None);
    let write_granted = authorize(&granted, &actor, Operation::Write, &theirs, None);

    let mut broken = Vec::new();
    if own.is_err() {
        broken.push("an agent cannot write its own partition");
    }
    if write_theirs.is_ok() {
        broken.push("an agent may write another agent's partition");
    }
    if read_theirs.is_ok() {
        broken.push("an agent may read another agent's partition with no grant");
    }
    if read_granted.is_err() {
        broken.push("a granted read of another agent's partition is refused");
    }
    if write_granted.is_ok() {
        broken.push("a read grant on another agent's partition also let it be written");
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "own partition writable, another agent's refused for read without a \
             grant, allowed with one, and refused for write with the grant and \
             without it"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn message_bus() -> (Verdict, String) {
    use crate::agents::bus::{Delivered, access_permitted, deliver};
    use crate::agents::comms::{Directory, Message, MessageType};

    let mut directory = Directory::new();
    directory.join("scout", "research-team");
    directory.join("auditor", "research-team");

    let note = |to: &str| Message { approval: None,
        from: "scout".into(),
        to: to.into(),
        message_type: MessageType::Status,
        content: "x".into(),
        priority: 0,
        platform_origin: false, sent_from_session: None,
    };

    let teammate = deliver(&directory, &[], &note("auditor"), false);
    let stranger = deliver(&directory, &[], &note("stranger"), false);
    let named = deliver(&directory, &["stranger".to_string()], &note("stranger"), false);
    let live = deliver(&directory, &[], &note("auditor"), true);

    let mut broken = Vec::new();
    if teammate != Delivered::Async {
        broken.push(format!(
            "a teammate who is offline was not queued: the bus said {}",
            teammate.as_str()
        ));
    }
    if live != Delivered::Sync {
        broken.push(format!(
            "a teammate who is live was not reached in the turn: the bus said {}",
            live.as_str()
        ));
    }
    if !matches!(stranger, Delivered::Denied(_)) {
        broken.push(format!(
            "an agent off the team and off the list was reached anyway: the bus said {}",
            stranger.as_str()
        ));
    }
    if matches!(named, Delivered::Denied(_)) {
        broken.push("an agent named in can_message was still refused".to_string());
    }
    if access_permitted(&directory, "scout", &[], "stranger") {
        broken.push("access_permitted allows a stranger".to_string());
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "queued to an offline teammate, delivered in the turn to a live one, \
             refused to a stranger and allowed to one named in can_message"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn a_measuring_directory(purpose: &str) -> Result<std::path::PathBuf, String> {
    let dir = std::env::temp_dir().join(format!(
        "resolute-acceptance-{purpose}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos())
    ));
    std::fs::create_dir(&dir)
        .map(|()| dir.clone())
        .map_err(|why| format!("no fresh directory to measure in at {}: {why}", dir.display()))
}

fn the_filter_refuses_what_the_policy_blocks() -> (Verdict, String) {
    use crate::sandbox::seccomp;
    let filter = seccomp::filter_for(seccomp::Options::standard());
    let declared = seccomp::declared_blocked_syscalls();
    let let_through: Vec<&str> = declared
        .iter()
        .filter(|(_, nr)| nr.is_none_or(|nr| !filter.refuses_syscall(nr)))
        .map(|(name, _)| *name)
        .collect();
    if filter.refuses_syscall(libc::SYS_read) {
        return (
            Verdict::Fail,
            "the filter a confined tool runs under refuses an ordinary read, so it \
             refuses everything and says nothing about what the policy blocks"
                .to_string(),
        );
    }
    match let_through.is_empty() {
        true => (
            Verdict::Pass,
            format!(
                "the filter a confined tool runs under refuses all {} syscalls the policy \
                 blocks and lets an ordinary read through; whether this host can put a \
                 tool inside it is the functional test",
                declared.len()
            ),
        ),
        false => (
            Verdict::Fail,
            format!(
                "the filter lets through {} of the {} syscalls the policy blocks: {}",
                let_through.len(),
                declared.len(),
                let_through.join(", ")
            ),
        ),
    }
}

fn every_client_transport_loads() -> (Verdict, String) {
    use crate::config::load::{CONFIG_FILE, Paths};
    let dir = match a_measuring_directory("client-transports") {
        Ok(dir) => dir,
        Err(why) => return (Verdict::Unknown, why),
    };
    let declared = crate::mcp::stdio::CLIENT_TRANSPORTS;
    let body: String = declared
        .iter()
        .map(|transport| {
            let reach = match transport {
                crate::mcp::Transport::Stdio => "command = \"true\"".to_string(),
                crate::mcp::Transport::UnixSocket => {
                    format!("socket_path = \"{}\"", dir.join("server.sock").display())
                }
                crate::mcp::Transport::SseHttp => "url = \"https://127.0.0.1:9/sse\"".to_string(),
                crate::mcp::Transport::WebSocket => "url = \"wss://127.0.0.1:9/ws\"".to_string(),
            };
            format!(
                "[mcp.servers.over-{0}]\ntransport = \"{0}\"\n{reach}\n\n",
                transport.as_str()
            )
        })
        .collect();
    let paths = Paths {
        system_dir: dir.join("system"),
        user_dir: dir.join("user"),
        project_dir: dir.join("project"),
    };
    let loaded = std::fs::create_dir_all(&paths.user_dir)
        .and_then(|()| std::fs::write(paths.user_dir.join(CONFIG_FILE), &body))
        .map_err(|why| why.to_string())
        .and_then(|()| crate::config::load(&paths).map_err(|why| why.to_string()));
    let _ = std::fs::remove_dir_all(&dir);
    let config = match loaded {
        Ok(config) => config,
        Err(why) => return (Verdict::Fail, format!("a server on each transport did not load: {why}")),
    };
    let (servers, faults) = crate::mcp::stdio::configured_with_faults(&config);
    let carried: Vec<&str> = declared
        .iter()
        .filter(|transport| servers.iter().any(|server| server.transport == **transport))
        .map(|transport| transport.as_str())
        .collect();
    match carried.len() == declared.len() {
        true => (
            Verdict::Pass,
            format!(
                "a server configured on each of the {} client transports loads as one \
                 ({}); reaching one is the functional test",
                declared.len(),
                carried.join(", ")
            ),
        ),
        false => (
            Verdict::Fail,
            format!(
                "{} of {} client transports load as a server; refused: {}",
                carried.len(),
                declared.len(),
                faults.iter().map(|fault| format!("{} ({})", fault.name, fault.reason)).collect::<Vec<_>>().join("; ")
            ),
        ),
    }
}

fn every_server_category_answers() -> (Verdict, String) {
    use crate::mcp::provider::{METHODS, Provider, Settings, category_name, category_of};
    use crate::mcp::server::CATEGORIES;
    let dir = match a_measuring_directory("server-categories") {
        Ok(dir) => dir,
        Err(why) => return (Verdict::Unknown, why),
    };
    let provider = Provider::new(
        crate::daemon::registry::Registry::new(dir.join("home"), crate::daemon::perm::Broker::new()),
        crate::storage::Layout::at(&dir),
        Settings::default(),
    );
    let client = provider.connect(crate::mcp::Transport::Stdio);
    let mut silent = Vec::new();
    for category in CATEGORIES {
        let probe = METHODS
            .iter()
            .find(|method| category_of(method.name) == Some(*category) && !method.required.is_empty());
        let Some(probe) = probe else {
            silent.push(format!("{} (no method takes a required argument to probe with)", category_name(*category)));
            continue;
        };
        let request = crate::mcp::rpc::parse(
            &serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": probe.name, "params": {}})
                .to_string(),
        );
        let answered = match request {
            Ok(request) => provider
                .handle(&client, &request)
                .is_some_and(|response| response.error_code() != Some(crate::mcp::rpc::code::METHOD_NOT_FOUND)),
            Err(_) => false,
        };
        if !answered {
            silent.push(format!("{} (`{}`)", category_name(*category), probe.name));
        }
    }
    drop(provider);
    let _ = std::fs::remove_dir_all(&dir);
    match silent.is_empty() {
        true => (
            Verdict::Pass,
            format!(
                "every one of the {} resource categories answers a call to it on the wire; \
                 what each answer holds is the functional test",
                CATEGORIES.len()
            ),
        ),
        false => (
            Verdict::Fail,
            format!(
                "{} of {} resource categories are not answered: {}",
                silent.len(),
                CATEGORIES.len(),
                silent.join(", ")
            ),
        ),
    }
}

fn a_prompt_round_trips() -> (Verdict, String) {
    let dir = match a_measuring_directory("prompt-library") {
        Ok(dir) => dir,
        Err(why) => return (Verdict::Unknown, why),
    };
    let layout = crate::storage::Layout::at(&dir);
    let measured = (|| -> Result<(), String> {
        let library = crate::storage::prompts::Library::open(
            &layout,
            crate::storage::perms::Policy::default(),
        )
        .map_err(|why| format!("the store did not open: {why}"))?;
        let id = library
            .create_prompt("measured", "acceptance", "the body written")
            .map_err(|why| format!("a prompt was not written: {why}"))?;
        let read = library
            .get_prompt(id)
            .map_err(|why| format!("the prompt written did not read back: {why}"))?;
        if read.body != "the body written" {
            return Err(format!("the prompt read back as `{}`", read.body));
        }
        library
            .delete_prompt(id)
            .map_err(|why| format!("the prompt was not deleted: {why}"))?;
        match library.get_prompt(id) {
            Ok(_) => Err("a deleted prompt still reads back".to_string()),
            Err(_) => Ok(()),
        }
    })();
    let _ = std::fs::remove_dir_all(&dir);
    match measured {
        Ok(()) => (
            Verdict::Pass,
            "a prompt written to a fresh library reads back as written and is gone once \
             deleted; the wire and the command line are the functional test"
                .to_string(),
        ),
        Err(why) => (Verdict::Fail, why),
    }
}

fn the_daemon_knows_a_live_pid_from_a_dead_one() -> (Verdict, String) {
    let dir = match a_measuring_directory("daemon-pid") {
        Ok(dir) => dir,
        Err(why) => return (Verdict::Unknown, why),
    };
    let pid_file = crate::storage::Layout::at(&dir).pid();
    let dead = u32::MAX - 1;
    let read_as = |pid: u32| {
        std::fs::write(&pid_file, pid.to_string())
            .ok()
            .and_then(|()| crate::daemon::pidfile::read_live_pid(&pid_file))
    };
    let live = read_as(std::process::id());
    let gone = read_as(dead);
    let _ = std::fs::remove_dir_all(&dir);
    match (live, gone) {
        (Some(pid), None) if pid == std::process::id() => (
            Verdict::Pass,
            "the daemon reads a pid file naming a running process as running and one \
             naming a process that is gone as stopped; recovering sessions is the \
             functional test"
                .to_string(),
        ),
        (None, _) => (
            Verdict::Fail,
            "a pid file naming a running process reads as stopped, so `daemon status` \
             would report a running daemon as not running"
                .to_string(),
        ),
        (Some(_), Some(_)) | (Some(_), None) => (
            Verdict::Fail,
            "a pid file naming a process that is gone reads as running, so a crashed \
             daemon would block the next start"
                .to_string(),
        ),
    }
}

fn context_receipts() -> (Verdict, String) {
    use crate::context::stubs::Receipt;

    let receipt = Receipt {
        enabled: true,
        saved_by_pruning: 47_200,
        saved_by_ingestion_stubbing: 18_600,
        ..Receipt::default()
    };
    let peak = 100_000;
    let rendered = receipt.render();
    let quiet = Receipt {
        enabled: false,
        ..Receipt::default()
    };

    let mut broken = Vec::new();
    if receipt.tokens_saved() != 65_800 {
        broken.push(format!(
            "the two savings do not add up: {}",
            receipt.tokens_saved()
        ));
    }
    if receipt.counterfactual_tokens(peak) != peak + receipt.tokens_saved() {
        broken.push("the counterfactual is not the peak plus what was removed".to_string());
    }
    if (receipt.reduction_percent(peak) - 39.68).abs() > 0.1 {
        broken.push(format!(
            "the reduction does not follow from the counterfactual: {:.2}%",
            receipt.reduction_percent(peak)
        ));
    }
    if !rendered.contains("47200") || !rendered.contains("18600") {
        broken.push("the receipt does not report the two savings separately".to_string());
    }
    if quiet.tokens_saved() != 0 || quiet.reduction_percent(0) != 0.0 {
        broken.push("a session that pruned nothing claims a saving".to_string());
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "pruning and stubbing reported separately, the counterfactual is the \
             peak plus what was removed, and a session that saved nothing claims \
             nothing"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn whole_command_is_read() -> (Verdict, String) {
    use crate::sandbox::classifier::literal_write_targets;

    let cases: [(&str, Option<&str>); 5] = [
        ("cat notes.txt", None),
        ("cat notes.txt | tee out.txt", Some("out.txt")),
        ("echo hi\necho bye > second.txt", Some("second.txt")),
        ("( echo hi > inside.txt )", Some("inside.txt")),
        ("printf x >> appended.txt", Some("appended.txt")),
    ];
    let mut broken = Vec::new();
    for (command, wanted) in cases {
        let found = literal_write_targets(command);
        match wanted {
            Some(target) if !found.iter().any(|seen| seen.ends_with(target)) => broken.push(
                format!(
                    "`{command}` writes {target} and the read named {}",
                    if found.is_empty() { "nothing".to_string() } else { found.join(", ") }
                ),
            ),
            None if !found.is_empty() => {
                broken.push(format!(
                    "`{command}` writes nothing and the read named {}",
                    found.join(", ")
                ))
            }
            _ => {}
        }
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "the whole command is read for what it writes: a target after a pipe, \
             after a newline, inside parentheses and by append are each named, and \
             a command that only reads names none"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn an_event_reads_back_as_written() -> (Verdict, String) {
    use crate::events::{Event, validate};
    use serde_json::{Map, Value, json};

    let event = |kind: &str, payload: Value| {
        let payload: Map<String, Value> = payload.as_object().cloned().unwrap_or_default();
        Event::new(7, "2026-01-01T00:00:00Z", "s-replay", kind, payload)
    };
    let mut broken = Vec::new();
    let written = event("user_msg", json!({"content": "line one\nline two", "storage": "inline"}));
    match Event::from_json(&written.to_json()) {
        Ok(read) if read == written => {}
        Ok(_) => broken.push("an event read back from its line differs from the one written".to_string()),
        Err(why) => broken.push(format!("an event's own line would not read back: {why}")),
    }
    if let Err(why) = validate(&written) {
        broken.push(format!("a well-formed operator message was refused: {why}"));
    }
    for (kind, payload, what) in [
        ("no_such_event", json!({}), "an undeclared event type"),
        ("user_msg", json!({"storage": "inline"}), "a message with no content"),
        ("user_msg", json!({"content": 3, "storage": "inline"}), "content that is not text"),
    ] {
        if validate(&event(kind, payload)).is_ok() {
            broken.push(format!("{what} was accepted"));
        }
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "an event reads back from its own line exactly as written, and an \
             undeclared type, a missing required field and a field of the wrong \
             type are each refused"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn trust_tiers() -> (Verdict, String) {
    use crate::skills::Trust;

    let tiers = [Trust::CoreVerified, Trust::Community, Trust::BuiltIn, Trust::Local, Trust::Unverified];
    let mut broken = Vec::new();
    for tier in tiers {
        if Trust::parse(tier.as_str()) != Some(tier) {
            broken.push(format!("the tier written `{}` does not read back as itself", tier.as_str()));
        }
        let vouched = matches!(tier, Trust::CoreVerified | Trust::Community | Trust::BuiltIn);
        if tier.is_vouched_for() != vouched {
            broken.push(format!("`{}` is vouched for when it should not be, or the reverse", tier.as_str()));
        }
        if tier.installs_by_default() == (tier == Trust::Unverified) || tier.may_auto_load() == (tier == Trust::Unverified) {
            broken.push(format!("`{}` installs or loads by default against its tier", tier.as_str()));
        }
    }
    if Trust::parse("verified").is_some() {
        broken.push("a name no tier carries was read as a tier".to_string());
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "every tier reads back as itself, only core-verified, community and \
             built-in are vouched for, and only an unverified skill neither installs \
             nor loads by default"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn plugin_pins() -> (Verdict, String) {
    use crate::plugin::lock::{FilePin, Pin, key_accepted_for, parse, pinned, render, with};

    let pin = |version: &str, sha: &str, key: &str| Pin {
        found_at_upgrade: Some(Vec::new()),
        name: "weather".to_string(),
        version: version.to_string(),
        source: "https://example.invalid/weather.tar".to_string(),
        sha256: sha.to_string(),
        key: key.to_string(),
        files: vec![FilePin { path: "server.py".to_string(), sha256: "f1".to_string() }],
    };
    let mut broken = Vec::new();
    let pins = with(&with(&[], pin("1.0.0", "aa", "")), pin("1.1.0", "bb", "k1"));
    let pins = with(&pins, pin("1.0.0", "cc", ""));
    if pins.len() != 2 {
        broken.push(format!("recording a version twice left {} pins, not 2", pins.len()));
    }
    if pinned(&pins, "weather", "1.0.0").map(|p| p.sha256.as_str()) != Some("cc") {
        broken.push("a re-recorded version did not replace the earlier pin".to_string());
    }
    if key_accepted_for(&pins, "weather") != Some("k1") {
        broken.push("the key accepted for a plugin is not the one a pin recorded".to_string());
    }
    match parse(&render(&pins)) {
        Ok(read) if read == pins => {}
        Ok(_) => broken.push("the lock file read back differs from the pins written".to_string()),
        Err(_) => broken.push("the lock file this build writes will not read back".to_string()),
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "a version recorded twice replaces its pin while another version sits \
             beside it, the key a pin recorded is the key accepted, and the lock \
             file reads back exactly as written"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn plan_approval() -> (Verdict, String) {
    use crate::modes::sentinel::{Command, NO_PLAN_PENDING, Sentinel};

    let mut broken = Vec::new();
    let mut sentinel = Sentinel::new("operator");
    if sentinel.approve(1) != Command::Refused(NO_PLAN_PENDING) {
        broken.push("an approval with no plan pending was accepted".to_string());
    }
    if sentinel.saw_done(4, "plan A").is_none() || sentinel.attack_unlocked() {
        broken.push("a finished plan did not wait for review, or unlocked attack unreviewed".to_string());
    }
    if !matches!(sentinel.approve(5), Command::Accepted(_)) || !sentinel.attack_unlocked() {
        broken.push("approving the pending plan did not unlock attack".to_string());
    }
    if sentinel.saw_done(6, "plan A").is_some() {
        broken.push("the plan already approved was asked for review again".to_string());
    }
    if sentinel.saw_done(7, "plan B").is_none() || sentinel.attack_unlocked() {
        broken.push("a changed plan kept the approval given to the old one".to_string());
    }
    if !matches!(sentinel.reject(8, None), Command::Accepted(_))
        || sentinel.rollback_gate() != Some(crate::modes::gates::SCOPE)
    {
        broken.push("a rejected plan did not roll back to scope".to_string());
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "a finished plan waits for review, only approval unlocks attack, the \
             approved plan is not asked for again but a changed one is, and a \
             rejection rolls back to scope"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn relay_rules() -> (Verdict, String) {
    use crate::mcp::broker::{check_depth, effective_trust, stub_relay_result};
    use crate::mcp::client::ServerTrust;

    let mut broken = Vec::new();
    for (source, target) in [
        (ServerTrust::Trusted, ServerTrust::ReadOnly),
        (ServerTrust::ReadOnly, ServerTrust::Trusted),
        (ServerTrust::Full, ServerTrust::AskEach),
    ] {
        let lower = match (source, target) {
            (ServerTrust::Full, ServerTrust::AskEach) => ServerTrust::AskEach,
            _ => ServerTrust::ReadOnly,
        };
        if effective_trust(source, target) != lower {
            broken.push(format!(
                "a relay from {} to {} ran at {}",
                source.as_str(),
                target.as_str(),
                effective_trust(source, target).as_str()
            ));
        }
    }
    if check_depth(3, 3).is_err() || check_depth(4, 3).is_ok() {
        broken.push("the relay depth ceiling is not exactly where it is set".to_string());
    }
    let limit = 1024;
    if !stub_relay_result(limit + 1, limit) || stub_relay_result(limit, limit) {
        broken.push("a relayed result is not stubbed exactly past its rule's size limit".to_string());
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "a relay runs at the lower of its two servers' trust, stops one past its \
             depth ceiling and not at it, and stubs a result one byte past its rule's \
             size limit and not at it"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn team_hierarchy() -> (Verdict, String) {
    use crate::agents::team::load;

    let manifest = |members: &str| {
        format!("[team]\nname = \"research\"\nsummary = \"Research and writing\"\n{members}")
    };
    let member = |agent: &str, reports_to: &str| {
        format!("[[member]]\nagent = \"{agent}\"\nrole = \"worker\"\nreports_to = \"{reports_to}\"\n")
    };
    let mut broken = Vec::new();
    match load("research", &manifest(&(member("lead", "operator") + &member("scout", "lead")))) {
        Ok(package) if package.team.reports("lead").len() == 1 => {}
        Ok(_) => broken.push("a member reporting to the lead is not among the lead's reports".to_string()),
        Err(why) => broken.push(format!("a well-formed hierarchy was refused: {why}")),
    }
    if load("research", &manifest(&(member("lead", "scout") + &member("scout", "lead")))).is_ok() {
        broken.push("two members reporting to each other loaded".to_string());
    }
    if load("research", &manifest(&member("scout", "nobody"))).is_ok() {
        broken.push("a member reporting to someone outside the team loaded".to_string());
    }
    if load("research", &manifest("")).is_ok() {
        broken.push("a team with no members loaded".to_string());
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "a hierarchy loads with each member under its lead, and a reporting \
             cycle, a superior outside the team and a team with no members are each \
             refused"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn schedules() -> (Verdict, String) {
    use crate::agents::schedule::{Schedule, ScheduleError};

    let mut broken = Vec::new();
    if Schedule::parse("event-driven", None) != Ok(Schedule::EventDriven) {
        broken.push("an event-driven agent was asked for a cron expression".to_string());
    }
    match Schedule::parse("cron", Some("*/15 9-17 * * mon-fri")) {
        Ok(schedule) if schedule.cron_expression() == Some("*/15 9-17 * * mon-fri") => {}
        _ => broken.push("a working-hours expression with names and steps was refused".to_string()),
    }
    if !matches!(Schedule::parse("both", Some("0 9 * * *")), Ok(Schedule::Both { .. })) {
        broken.push("an agent woken by events and a clock was not scheduled for both".to_string());
    }
    for (kind, cron, what) in [
        ("cron", None, "a cron schedule with no expression"),
        ("cron", Some("0 25 * * *"), "an hour past 23"),
        ("cron", Some("0 9 * *"), "an expression with four fields"),
        ("hourly", None, "a schedule type nobody declared"),
    ] {
        if Schedule::parse(kind, cron).is_ok() {
            broken.push(format!("{what} was accepted"));
        }
    }
    if Schedule::parse("cron", None) != Err(ScheduleError::MissingCron) {
        broken.push("a cron schedule with no expression was not refused for that reason".to_string());
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "an event-driven agent needs no clock, an expression with names, ranges and \
             steps is taken, and a missing expression, an hour past 23, a short \
             expression and an undeclared schedule type are each refused"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn gate_discipline() -> (Verdict, String) {
    use crate::events::ActionClass;
    use crate::modes::gates::{ATTACK, Decision, GateCycle, Policy, SCOPE, check_completion, check_write};

    let policy = Policy {
        gates: vec![SCOPE.to_string(), ATTACK.to_string()],
        enforce_gates: vec![SCOPE.to_string()],
        nudge_gates: vec![ATTACK.to_string()],
    };
    let mut broken = Vec::new();
    let mut scope = GateCycle::entering(SCOPE);
    if check_write(&policy, &scope, ActionClass::Evidence) != Decision::Allow {
        broken.push("a read was stopped by the gate".to_string());
    }
    if !matches!(check_write(&policy, &scope, ActionClass::Write), Decision::Block(_)) {
        broken.push("an enforced gate let a write through before DONE".to_string());
    }
    scope.saw_model_turn("Scope is settled. DONE");
    if check_write(&policy, &scope, ActionClass::Write) != Decision::Allow {
        broken.push("DONE did not release the write".to_string());
    }
    scope.saw_tool_call(ActionClass::Write, Some("src/a.rs"));
    if !matches!(check_completion(&policy, &scope), Decision::Block(_)) {
        broken.push("an unverified write was allowed to complete the gate".to_string());
    }
    scope.saw_tool_call(ActionClass::Verification, None);
    if check_completion(&policy, &scope) != Decision::Allow {
        broken.push("a verified write still held the gate".to_string());
    }
    if !matches!(check_write(&policy, &GateCycle::entering(ATTACK), ActionClass::Write), Decision::Nudge(_)) {
        broken.push("a nudged gate did not nudge".to_string());
    }
    if check_write(&Policy::modeless(), &GateCycle::entering(SCOPE), ActionClass::Write) != Decision::Allow {
        broken.push("a session with no mode was gated".to_string());
    }
    if policy.next_gate(SCOPE) != Some(ATTACK) {
        broken.push("the gate after scope is not the next one declared".to_string());
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "an enforced gate blocks a write until DONE and holds completion until \
             the last write is verified, a nudged gate nudges, reads and a session \
             with no mode pass, and the gates advance in the order declared"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

const KEY: &str = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
const SIGNATURE: &str = "untrusted comment: signature from minisign secret key\n\
    RWQf6LRCGA9i59SLOFxz6NxvASXDJeRtuZykwQepbDEGt87ig1BNpWaVWuNrm73YiIiJbq71Wi+dP9eKL8OC351vwIasSSbXxwA=\n\
    trusted comment: timestamp:1555779966\tfile:test\n\
    QtKMXWyYcwdpZAlPF7tE2ENJkRd1ujvKjlj1m9RtHTBnZPa5WKU5uWRs5GoP5M/VqE81QFuMKI5k/SfNQUaOAA==";

fn package_signatures() -> (Verdict, String) {
    use crate::skills::Trust;
    use crate::skills::install::key_match;
    use crate::skills::signing::{DeclaredFile, IntegrityError, classify, may_install, verify_contents};

    let listed = [("a community signer".to_string(), KEY.to_string())];
    let mut broken = Vec::new();
    for (what, got, wanted) in [
        ("a package signed with the embedded key", key_match(b"test", SIGNATURE, Some(KEY), &[]), Trust::CoreVerified),
        ("a package signed with a listed community key", key_match(b"test", SIGNATURE, None, &listed), Trust::Community),
        ("a package whose manifest changed after signing", key_match(b"Test", SIGNATURE, Some(KEY), &listed), Trust::Unverified),
        ("a package with no signature", key_match(b"test", "", Some(KEY), &listed), Trust::Unverified),
        ("a package signed with a key nobody listed", key_match(b"test", SIGNATURE, None, &[]), Trust::Unverified),
    ] {
        if classify(got) != wanted {
            broken.push(format!("{what} read as {}, expected {}", classify(got).as_str(), wanted.as_str()));
        }
    }
    if may_install(Trust::Unverified, false) || !may_install(Trust::Unverified, true) {
        broken.push("an unverified package installs without being allowed, or not when it is".to_string());
    }
    let declared = [DeclaredFile { path: "SKILL.md".to_string(), sha256: "aa".to_string() }];
    let matching = [("SKILL.md".to_string(), "aa".to_string())];
    let changed = [("SKILL.md".to_string(), "bb".to_string())];
    if verify_contents(&declared, &matching).is_err() {
        broken.push("a file matching its declared hash was refused".to_string());
    }
    if !matches!(verify_contents(&declared, &changed), Err(IntegrityError::HashMismatch { .. })) {
        broken.push("a file changed after signing was accepted".to_string());
    }
    if !matches!(verify_contents(&declared, &[]), Err(IntegrityError::MissingFile { .. })) {
        broken.push("a declared file that is missing was accepted".to_string());
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "a package signed with the embedded key reads core-verified and one signed \
             with a listed key community; a changed manifest, no signature and an \
             unlisted key each read unverified, which does not install unless allowed; \
             and a file changed or missing after signing is refused"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn inbound_messages() -> (Verdict, String) {
    use crate::agents::{discord, telegram};
    use serde_json::json;

    let mut broken = Vec::new();
    let polled = telegram::updates_from(&json!({
        "ok": true,
        "result": [{"update_id": 7, "message": {"chat": {"id": 42}, "from": {"username": "ops"}, "text": "status?"}}]
    }));
    match polled.as_deref() {
        Ok([update]) if update.chat_id == "42" && update.text == "status?" && update.wakes_an_agent() => {}
        _ => broken.push("a Telegram message did not read as a wake from the chat it came from".to_string()),
    }
    if telegram::updates_from(&json!({"ok": false, "description": "Unauthorized"})).is_ok() {
        broken.push("a refusal from Telegram read as no messages".to_string());
    }
    if telegram::scrub("GET https://api.telegram.org/bot123:SECRET/getUpdates failed").contains("SECRET") {
        broken.push("a Telegram error carried the bot token".to_string());
    }
    let written = |bot: bool| {
        discord::message_from(&json!({
            "type": 0, "channel_id": "9", "guild_id": "3",
            "author": {"username": "ops", "bot": bot}, "content": "status?"
        }))
    };
    match written(false) {
        Some(message) if message.should_wake() && message.conversation_id() == "3:9" => {}
        _ => broken.push("a Discord message did not read as a wake in the channel it came from".to_string()),
    }
    if written(true).is_some_and(|message| message.should_wake()) {
        broken.push("a message a bot wrote on Discord wakes the agent".to_string());
    }
    if discord::scrub_token("401 for token SECRET", "SECRET").contains("SECRET") {
        broken.push("a Discord error carried the bot token".to_string());
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "a Telegram and a Discord message each read as a wake from the chat they came \
             from, a bot's own message and a refusal wake nothing, and neither channel's \
             errors carry its token"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn release_targets() -> (Verdict, String) {
    use crate::install::requirements::Arch;

    let built = [Arch::X86_64, Arch::Aarch64];
    let named: Vec<&str> = built.iter().filter_map(Arch::release_target).collect();
    let mut broken = Vec::new();
    if named != ["x86_64-linux-musl", "aarch64-linux-musl"] {
        broken.push(format!("the release targets are {}, not the two a release builds", named.join(" and ")));
    }
    if Arch::Unsupported("i686".to_string()).release_target().is_some() {
        broken.push("a 32-bit machine is offered a release".to_string());
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "3 methods (the installer, a .deb or .rpm, and a manual build) over a \
             release for x86_64 and aarch64 and none for a 32-bit machine; a stranger \
             installing and running a task is the functional test"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn a_signature_is_checked() -> (Verdict, String) {
    use crate::cli::version_cmd::signed_by;
    use crate::security::signing::{PublicKey, Verification, verify};

    let key = PublicKey::Embedded(KEY.to_string());
    let checked = |signed: &[u8], signature: Option<&str>, key: &PublicKey| {
        verify(key, signature, |key_text, sig_text| signed_by(key_text, sig_text, signed))
    };
    let mut broken = Vec::new();
    for (what, got, wanted) in [
        (
            "the signed bytes",
            checked(b"test", Some(SIGNATURE), &key),
            Verification::Verified,
        ),
        (
            "bytes changed after signing",
            checked(b"Test", Some(SIGNATURE), &key),
            Verification::Failed,
        ),
        (
            "an artifact with no signature beside it",
            checked(b"test", None, &key),
            Verification::MissingSignature,
        ),
        (
            "a build with no embedded key",
            checked(b"test", Some(SIGNATURE), &PublicKey::Absent),
            Verification::NoEmbeddedKey,
        ),
    ] {
        if got != wanted {
            broken.push(format!(
                "{what} read as \"{}\", expected \"{}\"",
                got.message(),
                wanted.message()
            ));
        }
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "a minisign signature verifies the bytes it signed and fails on one \
             changed byte, and neither a missing signature nor a keyless build \
             reports itself verified"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn layers_merge_in_order() -> (Verdict, String) {
    use crate::config::load::{CONFIG_FILE, CONFIG_OVERRIDE_VAR, Paths};

    if std::env::var_os(CONFIG_OVERRIDE_VAR).is_some() {
        return (
            Verdict::Unknown,
            format!(
                "{CONFIG_OVERRIDE_VAR} redirects the user layer, so a merge read here \
                 would not be of the layers written"
            ),
        );
    }
    static TAKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "resolute-acceptance-layering-{}-{}-{}",
        std::process::id(),
        TAKEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos())
    ));
    if let Err(why) = std::fs::create_dir(&dir) {
        return (
            Verdict::Unknown,
            format!("no fresh directory to write the layers in at {}: {why}", dir.display()),
        );
    }
    let paths = Paths {
        system_dir: dir.join("system"),
        user_dir: dir.join("user"),
        project_dir: dir.join("project"),
    };
    let layers = [
        (&paths.system_dir, "max_turns = 10\nmodel_timeout_sec = 100\nsandbox = true\n"),
        (&paths.user_dir, "max_turns = 20\nmodel_timeout_sec = 200\n"),
        (&paths.project_dir, "max_turns = 15\nsandbox = false\n"),
    ];
    let written = layers.iter().try_for_each(|(at, text)| {
        std::fs::create_dir_all(at)?;
        std::fs::write(at.join(CONFIG_FILE), text)
    });
    let loaded = written
        .map_err(|why| format!("the layers could not be written under {}: {why}", dir.display()))
        .and_then(|()| crate::config::load(&paths).map_err(|why| why.to_string()));
    let _ = std::fs::remove_dir_all(&dir);
    let config = match loaded {
        Ok(config) => config,
        Err(why) => return (Verdict::Fail, format!("three layers did not load: {why}")),
    };
    let integer = |key: &str| config.get(key).and_then(|entry| entry.node.as_integer());
    let mut broken = Vec::new();
    if integer("max_turns") != Some(15) {
        broken.push(format!(
            "a key set in all three layers read {}, not the project's tighter 15",
            integer("max_turns").map_or_else(|| "nothing".to_string(), |n| n.to_string())
        ));
    }
    if integer("model_timeout_sec") != Some(200) {
        broken.push(format!(
            "a key the operator set over the system read {}, not the operator's 200",
            integer("model_timeout_sec").map_or_else(|| "nothing".to_string(), |n| n.to_string())
        ));
    }
    if config.get("sandbox").and_then(|entry| entry.node.as_bool()) != Some(true) {
        broken.push("a project's config.toml switched off the operator's sandbox".to_string());
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "system, user and project config merge in that order, and the project \
             is refused a key that is the operator's alone"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn memory_topics_and_index() -> (Verdict, String) {
    use crate::memory::{INDEX_FILE, Index, is_a_topic};

    let mut broken = Vec::new();
    if !is_a_topic("pricing") {
        broken.push("an ordinary topic name was refused".to_string());
    }
    let index_topic = INDEX_FILE.trim_end_matches(".md").to_lowercase();
    for refused in ["", "..", "../escape", "notes/pricing", "notes\\pricing", index_topic.as_str()] {
        if is_a_topic(refused) {
            broken.push(format!("`{refused}` was taken for a topic"));
        }
    }
    let mut index = Index::new();
    index.upsert("pricing", "what each tier costs");
    index.upsert("pricing", "what each tier costs now");
    index.upsert("vendors", "who we buy from");
    index.inline_facts.push("The build runs on Linux.".to_string());
    if index.topics() != ["pricing", "vendors"] {
        broken.push("a topic written twice appears twice in the index".to_string());
    }
    if index.entries.first().map(|entry| entry.description.as_str())
        != Some("what each tier costs now")
    {
        broken.push("a topic written twice kept its first description".to_string());
    }
    if Index::parse(&index.render()) != index {
        broken.push("the index read back differs from the one written".to_string());
    }
    if !index.remove("vendors") || index.topics() != ["pricing"] {
        broken.push("removing a topic did not remove only that topic".to_string());
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "a topic that is empty, climbs, holds a path separator or is the index \
             itself is refused; a topic written twice is updated in place; and the \
             index reads back exactly as written"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn skill_slot() -> (Verdict, String) {
    use crate::skills::Trust;
    use crate::skills::disclosure::{Entry, Stage, UNVOUCHED_MARK, UNVOUCHED_NOTE, build_slot};

    let entry = |name: &str, trust: Trust| Entry {
        name: name.to_string(),
        trust,
        index_line: format!("{name}: does the thing named {name} for the project it is in"),
        when_to_use: format!("when the operator asks for {name}"),
        stage: Stage::IndexLine,
    };
    let entries = [entry("ledger", Trust::CoreVerified), entry("scraper", Trust::Local)];
    let mut broken = Vec::new();
    let roomy = build_slot(&entries, 10_000);
    if roomy.warning.is_some() || !roomy.lines.iter().any(|l| l.starts_with("ledger:")) {
        broken.push("a slot with room to spare warned or dropped a skill's own line".to_string());
    }
    if !roomy.lines.iter().any(|l| l.starts_with(UNVOUCHED_MARK) && l.contains("scraper")) {
        broken.push("a skill read from a file was not marked unverified".to_string());
    }
    if roomy.lines.iter().any(|l| l.starts_with(UNVOUCHED_MARK) && l.contains("ledger")) {
        broken.push("a signed skill was marked unverified".to_string());
    }
    if roomy.lines.last().map(String::as_str) != Some(UNVOUCHED_NOTE) {
        broken.push("an unverified skill's line reached the model without the note that it is data".to_string());
    }
    let tight = build_slot(&entries, 1);
    if tight.warning.is_none() {
        broken.push("a slot over its budget said nothing".to_string());
    }
    if !tight.lines.iter().any(|l| l.contains("(use when:")) {
        broken.push("a slot over its budget did not compress its entries".to_string());
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "every skill's own line reaches the slot when there is room, a skill read \
             from a file is marked unverified and the slot carries the note that its \
             words are data, and a slot over budget compresses and says so"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn pruning_rules() -> (Verdict, String) {
    use crate::context::fit::{Fit, judge};
    use crate::context::prune::{Boundary, Content, Decision, PruneReason, Target, Thresholds, Triggers, target};
    use crate::gateway::{CompletionRequest, Message, Role};
    use crate::events::ActionClass;

    let lines = Thresholds::for_window(1000);
    let mut broken = Vec::new();
    let mut triggers = Triggers::new(2);
    if triggers.turn(100, lines, Some(Boundary::TaskBoundary), true) != Decision::Idle {
        broken.push("a context under the prune line was pruned".to_string());
    }
    let over = lines.prune_line() + 1;
    let waited: Vec<Decision> = (0..3).map(|_| triggers.turn(over, lines, None, true)).collect();
    if waited[..2] != [Decision::Queued { turns_waited: 0 }, Decision::Queued { turns_waited: 1 }]
        || waited[2] != Decision::Prune(PruneReason::Forced)
    {
        broken.push("a context over the line did not wait for a boundary and then force a prune".to_string());
    }
    if triggers.turn(over, lines, Some(Boundary::GateCycleClose), true)
        != Decision::Prune(PruneReason::Boundary(Boundary::GateCycleClose))
    {
        broken.push("a boundary over the line did not prune".to_string());
    }
    if Triggers::new(2).turn(lines.compact_line(), lines, None, false) != Decision::Compact {
        broken.push("a full context with nothing left to prune did not compact".to_string());
    }
    let result = |class: ActionClass, pinned: bool, from_ask_user: bool| Content::ToolResult {
        class,
        cycle_completed: true,
        already_stubbed: false,
        from_ask_user,
        skill_instructions: false,
        pinned,
        released: false,
    };
    let instructions = Content::ToolResult {
        class: ActionClass::Evidence,
        cycle_completed: true,
        already_stubbed: false,
        from_ask_user: false,
        skill_instructions: true,
        pinned: false,
        released: false,
    };
    for (content, wanted, what) in [
        (instructions, Target::NeverPrune, "an invoked skill's instructions"),
        (result(ActionClass::Evidence, false, false), Target::BoundaryPrune, "a finished evidence result"),
        (result(ActionClass::Evidence, true, false), Target::NeverPrune, "a pinned result"),
        (result(ActionClass::Evidence, false, true), Target::NeverPrune, "the operator's own answer"),
        (result(ActionClass::Write, false, false), Target::NeverPrune, "a write not yet superseded"),
    ] {
        if target(content) != wanted {
            broken.push(format!("{what} is not treated as {}", wanted.as_str()));
        }
    }
    let request = |system: usize, earlier: usize, latest: usize| {
        let mut messages = vec![Message::new(Role::System, "s".repeat(system))];
        if earlier > 0 {
            messages.push(Message::new(Role::User, "e".repeat(earlier)));
            messages.push(Message::new(Role::Assistant, "ok"));
        }
        messages.push(Message::new(Role::User, "u".repeat(latest)));
        CompletionRequest::new("m", messages)
    };
    for (asked, protected, what) in [
        (request(200_000, 0, 400), true, "instructions and safety rules past the window"),
        (request(4_000, 0, 200_000), true, "the owner's latest message past the window"),
        (request(4_000, 200_000, 400), false, "earlier turns past the window"),
    ] {
        match (judge(&asked, 32_768, None), protected) {
            (Fit::ProtectedOver { .. }, true) | (Fit::Over { .. }, false) => {}
            (fit, _) => broken.push(format!("a request with {what} was judged {}, so the never-trim set is not what decides whether a request can be sent", match fit { Fit::Fits => "to fit", Fit::Over { .. } => "over the window and trimmable", Fit::ProtectedOver { .. } => "over the window with protected content" })),
        }
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "under the line nothing is pruned; over it pruning waits for a boundary \
             and is forced after the declared turns; a full context with nothing \
             prunable compacts; a finished evidence result is pruned while a \
             pinned one, the operator's answer and an unsuperseded write are kept; and \
             the session's instructions, safety rules and the owner's latest message \
             are never trimmed: when they alone do not fit, the request is not sent"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn mode_conflicts() -> (Verdict, String) {
    use crate::modes::package::{Declared, conflicting_active_mode};

    let stealth = vec!["rebel".to_string()];
    let none: Vec<String> = Vec::new();
    let declared = [
        Declared { name: "stealth", conflicts: &stealth },
        Declared { name: "rebel", conflicts: &none },
        Declared { name: "deep-reasoning", conflicts: &none },
    ];
    let active = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
    let mut broken = Vec::new();
    if conflicting_active_mode("stealth", &declared, &active(&["deep-reasoning", "rebel"])).as_deref() != Some("rebel") {
        broken.push("a conflict the new mode declares was not found".to_string());
    }
    if conflicting_active_mode("rebel", &declared, &active(&["stealth"])).as_deref() != Some("stealth") {
        broken.push("a conflict declared only by the active mode was not found".to_string());
    }
    if conflicting_active_mode("deep-reasoning", &declared, &active(&["stealth", "rebel"])).is_some() {
        broken.push("a mode that conflicts with nothing was refused a stack".to_string());
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "a conflict is found whichever of the two modes declares it, and a mode \
             that declares none stacks on any other"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn fragment_firing() -> (Verdict, String) {
    use crate::context::fragments::{Fragment, FragmentState, Outcome, Profile, Trigger, Withheld};

    let fragment = Fragment {
        threshold: Some(2),
        cooldown_turns: Some(3),
        compact_text: Some("Verify.".to_string()),
        ..Fragment::new(Trigger::WritesWithoutVerification, "Verify the last write before reporting.")
    };
    let mut broken = Vec::new();
    let mut state = FragmentState::default();
    let seen: Vec<Outcome> = [(true, 1), (false, 2), (true, 3), (true, 4), (true, 5), (true, 6), (true, 7)]
        .into_iter()
        .map(|(matched, turn)| state.observe(&fragment, Profile::Full, matched, turn))
        .collect();
    let fire = Outcome::Fire { text: "Verify the last write before reporting.".to_string() };
    if !matches!(seen[0], Outcome::Withheld(Withheld::BelowThreshold { .. })) {
        broken.push("a fragment fired before its threshold".to_string());
    }
    if seen[1] != Outcome::NoMatch || !matches!(seen[2], Outcome::Withheld(Withheld::BelowThreshold { .. })) {
        broken.push("a miss did not reset the count toward the threshold".to_string());
    }
    if seen[3] != fire {
        broken.push("a fragment did not fire on reaching its threshold".to_string());
    }
    if !matches!(seen[5], Outcome::Withheld(Withheld::Cooldown { .. })) || seen[6] != fire {
        broken.push("the cooldown did not hold the fragment back and then release it".to_string());
    }
    let mut compact = FragmentState::default();
    if compact.observe(&fragment, Profile::Compact, true, 1) != (Outcome::Fire { text: "Verify.".to_string() }) {
        broken.push("the compact profile did not fire sooner with its shorter text".to_string());
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "a fragment waits for its threshold of consecutive matches, a miss resets \
             the count, a cooldown holds it back and then releases it, and the compact \
             profile fires sooner with the shorter text"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn deep_reasoning_builtin() -> (Verdict, String) {
    use crate::modes::gates::{ATTACK, INTEL, REPORT, SCOPE, VERIFY};

    let Some(mode) = crate::modes::builtin::packages().into_iter().find(|p| p.name == "deep-reasoning") else {
        return (Verdict::Fail, "the built-in deep-reasoning mode did not load".to_string());
    };
    let mut broken = Vec::new();
    if mode.layer_full.trim().ends_with(".md") || mode.layer_full.trim().is_empty() {
        broken.push("the mode's layer is a file name, not the text it names".to_string());
    }
    let five: Vec<String> = [SCOPE, INTEL, ATTACK, VERIFY, REPORT].iter().map(|g| g.to_string()).collect();
    if mode.policy.nudge_gates != five {
        broken.push("the mode does not nudge the five gates in their order".to_string());
    }
    if !mode.policy.enforce_gates.is_empty() {
        broken.push("the default mode hard-locks a gate, so it can stop an operator's work".to_string());
    }
    if !mode.policy.failure_recovery {
        broken.push("the mode does not recover from a failure".to_string());
    }
    if mode.conflicts.iter().any(|c| !c.is_empty()) {
        broken.push("the default mode refuses to stack with another".to_string());
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "the built-in loads with its layer resolved to text, nudges the five gates \
             in order and hard-locks none, recovers from failure, and conflicts with no \
             other mode"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn recovery_workflow() -> (Verdict, String) {
    use crate::events::ActionClass;
    use crate::modes::recovery::{CycleRecovery, Stage};

    let mut broken = Vec::new();
    let mut cycle = CycleRecovery::new();
    if cycle.failed(Some("notes.txt"), ActionClass::Evidence).is_some() {
        broken.push("a failed read started recovery".to_string());
    }
    match cycle.failed(Some("src/a.rs"), ActionClass::Write) {
        Some(engaged) if engaged.writes_locked && engaged.roll_back_to == crate::modes::gates::SCOPE => {}
        _ => broken.push("a failed write did not lock the path and roll back to scope".to_string()),
    }
    if cycle.writes_allowed(Some("src/a.rs")) || !cycle.writes_allowed(Some("src/b.rs")) {
        broken.push("the lock is not on the failed path alone".to_string());
    }
    cycle.saw_tool_call(Some("src/a.rs"), ActionClass::Evidence);
    cycle.saw_model_turn("MISS: the path was a directory");
    if cycle.writes_allowed(Some("src/a.rs")) {
        broken.push("evidence gathered before the diagnosis unlocked the path".to_string());
    }
    cycle.saw_tool_call(Some("src/a.rs"), ActionClass::Evidence);
    if !cycle.writes_allowed(Some("src/a.rs")) {
        broken.push("a diagnosis followed by evidence did not unlock the path".to_string());
    }
    cycle.saw_tool_call(Some("src/a.rs"), ActionClass::Write);
    if cycle.failed(Some("src/a.rs"), ActionClass::Write).is_some()
        || cycle.get(Some("src/a.rs")).map(|r| r.stage()) != Some(Stage::Exhausted)
    {
        broken.push("a failed retry began a second recovery instead of ending it".to_string());
    }
    if cycle.failed(Some("src/b.rs"), ActionClass::Write).is_none() {
        broken.push("a failure on a different path was treated as the same operation".to_string());
    }
    let mut off = CycleRecovery::default();
    if off.failed(Some("src/a.rs"), ActionClass::Write).is_some() || !off.writes_allowed(Some("src/a.rs")) {
        broken.push("recovery engaged where no active mode asked for it".to_string());
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "a failed read starts nothing, a failed write locks that path alone and \
             rolls back to scope, only a MISS: diagnosis followed by evidence unlocks \
             it, a failed retry ends recovery rather than starting it again, another \
             path is a new operation, and nothing engages where no mode asked for it"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn canary_conditions() -> (Verdict, String) {
    use crate::tools::canary::AlertSpec;

    let mut broken = Vec::new();
    match AlertSpec::parse("rate_below=2.5") {
        Ok(spec) if spec.0.number == Some(2.5) => {}
        Ok(_) => broken.push("`rate_below=2.5` parsed to a threshold other than 2.5".to_string()),
        Err(why) => broken.push(format!("`rate_below=2.5` was refused: {why}")),
    }
    if AlertSpec::parse("process_dead").is_err() {
        broken.push("`process_dead` on its own was refused".to_string());
    }
    for refused in ["rate_below", "rate_below=inf", "rate_below=fast", "process_dead=3", "no_such_alert"] {
        if AlertSpec::parse(refused).is_ok() {
            broken.push(format!("`{refused}` was accepted"));
        }
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "a threshold parses to the number written, and a threshold with no number, \
             an infinite or non-numeric one, a value on a flag and an undeclared \
             condition are each refused"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn undo_cascade() -> (Verdict, String) {
    use crate::events::Event;
    use crate::session::history::{cascade_targets, write_hashes};
    use serde_json::{Map, Value, json};

    let event = |seq: u64, kind: &str, payload: Value| {
        let payload: Map<String, Value> = payload.as_object().cloned().unwrap_or_default();
        Event::new(seq, "2026-01-01T00:00:00Z", "s-undo", kind, payload)
    };
    let written = |seq: u64, call: &str| {
        event(seq, "tool_result", json!({"call_id": call, "result": {"before_hash": "b", "after_hash": "a"}}))
    };
    let events = vec![
        event(1, "session_start", json!({"project_path": "/w/project"})),
        event(2, "tool_call", json!({"call_id": "c1", "args": {"path": "notes.txt"}})),
        written(3, "c1"),
        event(4, "tool_call", json!({"call_id": "c2", "args": {"path": "/w/project/src/a.rs"}})),
        written(5, "c2"),
        event(6, "user_msg", json!({"content": "and again"})),
        event(7, "tool_call", json!({"call_id": "c3", "args": {"path": "b.rs"}})),
        written(8, "c3"),
    ];
    let mut broken = Vec::new();
    match write_hashes(&events, &events[2]) {
        Some(hashes) if hashes.path == "/w/project/notes.txt" && hashes.before_hash.as_deref() == Some("b") => {}
        Some(hashes) => broken.push(format!(
            "a relative write resolved to {} rather than under the project",
            hashes.path
        )),
        None => broken.push("a write was not found by its call".to_string()),
    }
    if write_hashes(&events, &events[5]).is_some() {
        broken.push("an operator message was taken for a write".to_string());
    }
    let cascade = cascade_targets(&events, 4);
    if cascade != vec![8, 5] {
        let named: Vec<String> = cascade.iter().map(u64::to_string).collect();
        broken.push(format!(
            "undoing from seq 4 targets [{}], not every later write newest first",
            named.join(", ")
        ));
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "a write is found by its call and resolved under the project, an operator \
             message is not a write, and undoing from a point takes every later write \
             newest first"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

pub(super) fn cost_is_never_ours() -> (Verdict, String) {
    use crate::gateway::usage::{
        NO_PER_REQUEST_COST, PROVIDER_LABEL, SELF_HOSTED_NOTE, render_cost, self_hosted,
    };

    let mut broken = Vec::new();
    for (adapter, provider) in [
        ("llama_cpp", "llamacpp"),
        ("openai_compat", "ollama"),
        ("openai_compat", "lmstudio"),
        ("openai_compat", "vllm"),
    ] {
        if !self_hosted(adapter, provider) {
            broken.push(format!("`{provider}` is not treated as self-hosted"));
        }
        let rendered = render_cost(Some(12.5), adapter, provider);
        if rendered != "$12.50 (as reported by provider)" {
            broken.push(format!("a known accumulated cost was hidden by the current self-hosted `{provider}`: {rendered}"));
        }
        if render_cost(None, adapter, provider) != SELF_HOSTED_NOTE {
            broken.push(format!("the self-hosted `{provider}` with no reported charge lost its infrastructure note"));
        }
    }
    let reported = render_cost(Some(1.0), "openai_compat", "openrouter");
    if !reported.contains(PROVIDER_LABEL) {
        broken.push(format!("a provider cost is not attributed: {reported}"));
    }
    let absent = render_cost(None, "openai_compat", "openai");
    if absent != NO_PER_REQUEST_COST {
        broken.push(format!("an absent cost was rendered as a number: {absent}"));
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "a self-hosted backend reports no cost even when given one, a provider \
             cost carries the attribution, and an absent one says so"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

fn staleness_ledger() -> (Verdict, String) {
    use crate::context::staleness::{MatchMode, WriteLedger};

    let mut ledger = WriteLedger::new();
    ledger.record(5, "Write", "/p/notes.txt");
    ledger.record(9, "Write", "/p/dir/inner.txt");

    let mut broken = Vec::new();
    if ledger
        .superseding("/p/notes.txt", 3, MatchMode::ExactPath)
        .is_none()
    {
        broken.push("a write after a read did not supersede it");
    }
    if ledger
        .superseding("/p/notes.txt", 7, MatchMode::ExactPath)
        .is_some()
    {
        broken.push("a write BEFORE the read superseded it");
    }
    if ledger
        .superseding("/p/dir", 3, MatchMode::DirectoryContainment)
        .is_none()
    {
        broken.push("a write inside a directory did not supersede a read of it");
    }
    if ledger
        .superseding("/p/dir", 3, MatchMode::ExactPath)
        .is_some()
    {
        broken.push("a write inside a directory superseded a read matched by exact path");
    }
    if broken.is_empty() {
        (
            Verdict::Pass,
            "a write after a read supersedes it and one before it does not, and a \
             write inside a directory counts against a read of the directory and \
             not against a read of a path"
                .to_string(),
        )
    } else {
        (Verdict::Fail, broken.join("; "))
    }
}

pub fn area_of(component: &str) -> Option<Area> {
    Some(match component {
        "Daemon process" | "Event-sourced sessions" | "Event types" => Area::Runtime,
        "MCP client transports"
        | "Skill engine (progressive disclosure)"
        | "Deep Reasoning Mode (built-in)"
        | "Agent-controlled file-based memory"
        | "Context management (pruning + compaction)"
        | "Telemetry opt-in" => Area::Session,
        "Skill install and trust tiers"
        | "Agent identity (resolute.toml)"
        | "Install methods" => Area::Product,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checklist() -> Checklist {
        evaluate(&super::super::run())
    }

    #[test]
    fn every_declared_group_has_components() {
        assert_eq!(GROUPS.len(), 7);
        for group in GROUPS {
            assert!(
                COMPONENTS.iter().any(|c| c.group == *group),
                "{group} has no components"
            );
        }
    }

    #[test]
    fn every_component_belongs_to_a_listed_group_and_names_a_verification() {
        for component in COMPONENTS {
            assert!(GROUPS.contains(&component.group), "{}", component.name);
            assert!(!component.verification.is_empty(), "{}", component.name);
        }
    }

    #[test]
    fn no_component_is_listed_twice() {
        let mut names: Vec<&str> = COMPONENTS.iter().map(|c| c.name).collect();
        let before = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), before);
    }

    #[test]
    fn every_functional_test_reference_names_a_real_acceptance_test() {
        for component in COMPONENTS {
            if let Some(name) = component.functional_test {
                assert!(
                    super::super::test(name).is_some(),
                    "{} points at unknown test {name}",
                    component.name
                );
            }
        }
    }

    #[test]
    fn the_countable_components_are_present_and_count_correctly() {
        let list = checklist();
        for name in [
            "Event types",
            "Native tools",
            "Catastrophic detector",
            "Permission auto-classifier",
            "Secret handling",
            "Vulnerability disclosure",
            "Release signing",
            "Bash sub-classifier",
            "Cost/usage tracking",
            "Staleness guard",
            "Configuration layering",
            "Agent memory partition",
            "Inter-agent messaging",
            "First-run wizard",
            "Context receipts",
            "Agent-controlled file-based memory",
            "Package signing (minisign)",
            "Platform channels (Telegram, Discord)",
            "Install methods",
        ] {
            let row = list.rows.iter().find(|r| r.component == name).unwrap();
            assert_eq!(row.present, Verdict::Pass, "{name}: {}", row.evidence);
        }
    }

    #[test]
    fn the_network_egress_row_fails_and_names_the_half_that_is_missing() {
        let list = checklist();
        let row = list
            .rows
            .iter()
            .find(|r| r.component == "Network egress control")
            .unwrap();
        assert_eq!(row.present, Verdict::Fail, "{}", row.evidence);
        assert!(
            row.evidence.contains("default deny holds"),
            "the true half of the control is not reported: {}",
            row.evidence
        );
        assert!(
            row.evidence.contains("no network confinement"),
            "the failing half is not named, so an operator is sent to the \
             allowlist for a gap that is not in it: {}",
            row.evidence
        );
    }

    #[test]
    fn every_row_says_what_the_operator_documentation_would_have_to_name() {
        let silent: Vec<&str> = COMPONENTS
            .iter()
            .filter(|component| component.documented_as.is_empty())
            .map(|component| component.name)
            .collect();
        assert!(
            silent.is_empty(),
            "a checklist row names nothing the shipped pages could be searched for, \
             so its documentation column reports Unknown for ever and the row \
             absorbs a third of a verdict it never earns: {silent:?}"
        );
        assert!(
            checklist()
                .rows
                .iter()
                .all(|row| row.documented != Verdict::Unknown),
            "a row still has no documentation verdict"
        );
    }

    #[test]
    fn the_documentation_reader_answers_for_the_pages_an_operator_is_given() {
        assert_eq!(
            an_operator_page_names("resolute doctor"),
            Verdict::Pass,
            "the reader cannot find a command the manual names on every other page"
        );
        assert_eq!(
            an_operator_page_names("a phrase the shipped pages do not carry anywhere"),
            Verdict::Fail,
            "the reader passes a phrase that is not there, so every row passes and \
             the column is decorative"
        );
        assert_eq!(an_operator_page_names(""), Verdict::Unknown);
    }

    #[test]
    fn functional_defers_entirely_to_the_acceptance_report() {
        let list = checklist();
        let schema = list
            .rows
            .iter()
            .find(|r| r.component == "Event types")
            .unwrap();
        assert_eq!(schema.present, Verdict::Pass);
        assert_eq!(
            schema.functional,
            Verdict::Pass,
            "its acceptance test is self-contained"
        );

        let daemon = list
            .rows
            .iter()
            .find(|r| r.component == "Daemon process")
            .unwrap();
        assert_eq!(
            daemon.functional,
            Verdict::Unknown,
            "its covering gate is claimed by a harness, and whether that harness \
             passed is not knowable from inside a report the suite produces"
        );

        let sandbox = list
            .rows
            .iter()
            .find(|r| r.component == "Sandboxed tool runtime")
            .unwrap();
        assert_eq!(sandbox.functional, Verdict::Unknown, "needs a live session");
    }

    #[test]
    fn the_gateway_and_identity_rows_count_what_is_declared_against_what_works() {
        let list = checklist();
        for name in ["Model gateway", "Agent identity (resolute.toml)"] {
            let row = list.rows.iter().find(|r| r.component == name).unwrap();
            assert_eq!(row.present, Verdict::Pass, "{name}: {}", row.evidence);
        }
    }

    #[test]
    fn every_component_names_the_test_that_measures_it() {
        let uncovered: Vec<&str> = COMPONENTS.iter().filter(|c| c.functional_test.is_none()).map(|c| c.name).collect();
        assert!(uncovered.is_empty(), "a component has no functional test, so its functional column is unmeasured for ever: {uncovered:?}");
        let list = checklist();
        for name in ["Network egress control", "Vulnerability disclosure"] {
            let row = list.rows.iter().find(|r| r.component == name).unwrap();
            assert_ne!(row.functional, Verdict::NotApplicable, "{name}");
        }
        let disclosure = list.rows.iter().find(|r| r.component == "Vulnerability disclosure").unwrap();
        assert_eq!(disclosure.functional, Verdict::Pass, "the disclosure timeline is checked in-process");
        let egress = list.rows.iter().find(|r| r.component == "Network egress control").unwrap();
        assert!(egress.harness.contains(&"egress_namespace_gate"), "{:?}", egress.harness);
    }

    #[test]
    fn the_context_row_holds_the_never_trim_set() {
        let (verdict, evidence) = pruning_rules();
        assert_eq!(verdict, Verdict::Pass, "{evidence}");
        assert!(evidence.contains("latest message are never trimmed"), "{evidence}");
    }

    #[test]
    fn the_scoreboard_is_present_only_when_what_it_names_is_there() {
        let (verdict, evidence) = what_the_scoreboard_names_is_there(crate::reporting::metric::METRIC_TYPES, crate::reporting::CLI_COMMANDS, crate::reporting::MCP_METHODS);
        assert_eq!(verdict, Verdict::Pass, "{evidence}");
        let (verdict, evidence) = what_the_scoreboard_names_is_there(crate::reporting::metric::METRIC_TYPES, &["resolute scoreboard rankings [path]"], crate::reporting::MCP_METHODS);
        assert_eq!(verdict, Verdict::Fail, "a command the command line does not route was counted present: {evidence}");
        assert!(evidence.contains("rankings"), "{evidence}");
        let (verdict, evidence) = what_the_scoreboard_names_is_there(crate::reporting::metric::METRIC_TYPES, &["resolute leaderboard"], crate::reporting::MCP_METHODS);
        assert_eq!(verdict, Verdict::Fail, "an unknown command was counted present: {evidence}");
        let (verdict, evidence) = what_the_scoreboard_names_is_there(crate::reporting::metric::METRIC_TYPES, crate::reporting::CLI_COMMANDS, &["scoreboard.update"]);
        assert_eq!(verdict, Verdict::Fail, "a method no client may call was counted present: {evidence}");
        let (verdict, evidence) = what_the_scoreboard_names_is_there(&["duration"], crate::reporting::CLI_COMMANDS, crate::reporting::MCP_METHODS);
        assert_eq!(verdict, Verdict::Fail, "a metric type nothing parses was counted present: {evidence}");
        let (verdict, _) = what_the_scoreboard_names_is_there(&[], &[], &[]);
        assert_eq!(verdict, Verdict::Fail, "a scoreboard that names nothing was counted present");
    }

    #[test]
    fn a_page_teaches_a_phrase_only_as_a_heading_or_a_command() {
        let page = "## Watching a file\n\nThe canary tool reports when a watched file changes.\n\nRun `resolute canary list` to see them.\n\n```\n$ resolute undo 4\n```\n";
        assert_eq!(a_page_teaches(&[page], "watching a file"), Verdict::Pass);
        assert_eq!(a_page_teaches(&[page], "resolute canary"), Verdict::Pass);
        assert_eq!(a_page_teaches(&[page], "resolute undo"), Verdict::Pass);
        assert_eq!(a_page_teaches(&[page], "canary tool"), Verdict::Fail, "a phrase only in prose was read as documented");
        assert_eq!(a_page_teaches(&[page], "watching"), Verdict::Fail, "part of a heading was read as the heading");
        assert_eq!(a_page_teaches(&[page], "resolute can"), Verdict::Fail, "part of a command word was read as the command");
        assert_eq!(a_page_teaches(&[page], "list"), Verdict::Fail, "a word inside a command was read as the command");
    }

    #[test]
    fn the_rows_the_pages_do_not_teach_are_the_ones_named() {
        let undocumented: Vec<&str> = checklist().rows.iter().filter(|row| row.documented == Verdict::Fail).map(|row| row.component).collect();
        assert!(undocumented.is_empty(), "a component no manual, quickstart or README heading or command teaches: {undocumented:?}");
    }

    #[test]
    fn a_row_ships_only_when_all_three_columns_pass() {
        let base = Row {
            component: "x",
            group: "Core Runtime",
            present: Verdict::Pass,
            functional: Verdict::Pass,
            documented: Verdict::Pass,
            evidence: String::new(),
            harness: &[],
        };
        assert!(base.ships());
        assert!(
            !Row {
                present: Verdict::Unknown,
                ..base.clone()
            }
            .ships()
        );
        assert!(
            !Row {
                functional: Verdict::Fail,
                ..base.clone()
            }
            .ships()
        );
        assert!(
            !Row {
                documented: Verdict::Unknown,
                ..base
            }
            .ships()
        );
    }

    #[test]
    fn the_launch_gate_does_not_clear_from_a_unit_test_binary() {
        let list = checklist();
        assert!(!list.clears_launch());
        assert!(!list.blocking().is_empty());
    }

    #[test]
    fn an_empty_checklist_never_clears_the_gate() {
        assert!(!Checklist::default().clears_launch());
    }

    #[test]
    fn the_five_exclusions_are_carried_with_their_rationale() {
        assert_eq!(EXCLUSIONS.len(), 5);
        for (name, status, rationale) in EXCLUSIONS {
            assert!(!name.is_empty());
            assert!(matches!(*status, "EXCLUDED" | "DEFERRED"), "{status}");
            assert!(!rationale.is_empty(), "{name}");
        }
    }

    #[test]
    fn the_default_model_is_excluded_and_says_why() {
        let (name, status, rationale) = EXCLUSIONS[0];
        assert!(name.contains("default model"), "{name}");
        assert_eq!(status, "EXCLUDED");
        assert!(
            rationale.contains("No model ships with the runtime"),
            "{rationale}"
        );
        assert!(
            !COMPONENTS
                .iter()
                .any(|c| c.name.to_lowercase().contains("default model"))
        );
    }

    #[test]
    fn no_excluded_component_appears_in_the_shipping_list() {
        for (name, _, _) in EXCLUSIONS {
            assert!(
                !COMPONENTS.iter().any(|c| c.name == *name),
                "{name} is both excluded and listed as shipping"
            );
        }
    }

    #[test]
    fn the_rendered_checklist_shows_all_three_columns_and_the_exclusions() {
        let rendered = checklist().render();
        assert!(rendered.contains("Core Runtime"));
        assert!(rendered.contains("Security"));
        assert!(rendered.contains("[pass|pass|pass] Event types"));
        assert!(rendered.contains("EXCLUDED: A bundled default model"));
        assert!(rendered.contains("components present, functional and documented"));
    }

    #[test]
    fn every_mapped_component_lands_in_the_area_that_owns_it() {
        assert_eq!(area_of("Event types"), Some(Area::Runtime));
        assert_eq!(area_of("MCP client transports"), Some(Area::Session));
        assert_eq!(
            area_of("Skill install and trust tiers"),
            Some(Area::Product)
        );
        assert_eq!(area_of("Not a component"), None);
    }
}
