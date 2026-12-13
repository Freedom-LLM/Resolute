use crate::cli::ui::statusbar::Menu;

#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    Say(String),
    RebuildPrefix {
        text: String,
        change: Option<ModeChange>,
    },
    End,
    SwitchAgent(String),
    Unlock(String),
    Hooks(HooksCommand),
    Scoreboard,
    Clear,
    Prompts,
    Configure(Target),
    Context(crate::context::settings::ContextCommand),
    Memory(MemoryCommand),
    Skill(SkillCommand),
    Rebel(RebelCommand),
    Plan(PlanCommand),
    McpPrompt(McpPromptCommand),
    McpAuth(String),
    ModeConflict(Box<crate::modes::composition::ConflictPrompt>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpPromptCommand {
    pub server: String,
    pub name: String,
    pub arguments: Vec<(String, String)>,
}

pub const MCP_PROMPT_USAGE: &str = "usage: /mcp-prompt <server> <name> [argument=value ...]";

fn mcp_prompt(arg: &str) -> Effect {
    let words: Vec<&str> = arg.split_whitespace().collect();
    let [server, name, given @ ..] = words.as_slice() else {
        return Effect::Say(MCP_PROMPT_USAGE.into());
    };
    let mut arguments = Vec::new();
    for word in given {
        match word.split_once('=') {
            Some((key, value)) if !key.is_empty() => {
                arguments.push((key.to_string(), value.to_string()))
            }
            _ => {
                return Effect::Say(format!(
                    "`{word}` is not argument=value. An argument you leave out is asked for, \
                     and there a value may have spaces.\n{MCP_PROMPT_USAGE}"
                ));
            }
        }
    }
    Effect::McpPrompt(McpPromptCommand {
        server: server.to_string(),
        name: name.to_string(),
        arguments,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanCommand {
    On,
    Off,
    Approve,
    Reject(Option<String>),
    Status,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkillCommand {
    Expand(String),
    Refresh,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemoryCommand {
    List,
    Show(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HooksCommand {
    List,
    On(String),
    Off(String),
    Reload,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RebelCommand {
    On,
    Off,
    Status,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModeChange {
    pub action: String,
    pub mode: String,
    pub stack: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Target {
    Model,
    Web,
    Rebel,
    Plugin,
}

pub fn run(
    input: &str,
    menu: &mut Menu,
    installed_modes: &[crate::modes::package::ModePackage],
    skills: &[crate::skills::manifest::SkillManifest],
) -> Effect {
    let mut parts = input.trim().splitn(2, char::is_whitespace);
    let command = parts.next().unwrap_or("").trim_start_matches('/');
    let arg = parts.next().unwrap_or("").trim();

    match command {
        "end" => Effect::End,
        "unlock" => Effect::Unlock(arg.to_string()),
        "prompt" | "prompts" => Effect::Prompts,
        "mcp-prompt" | "mcp_prompt" => mcp_prompt(arg),
        "mcp-auth" | "mcp_auth" => match arg.split_whitespace().collect::<Vec<&str>>().as_slice() {
            [server] => Effect::McpAuth((*server).to_string()),
            _ => Effect::Say("usage: /mcp-auth <server>".into()),
        },
        "model" => model(menu, arg),
        "mode" => mode(menu, installed_modes, arg),
        "agent" => agent(menu, arg),
        "skills" => match arg.split_whitespace().collect::<Vec<&str>>().as_slice() {
            [] | ["list"] => Effect::Say(skill_list(skills)),
            ["expand", name] => Effect::Skill(SkillCommand::Expand((*name).to_string())),
            ["refresh"] => Effect::Skill(SkillCommand::Refresh),
            _ => Effect::Say("usage: /skills [list] | /skills expand <name> | /skills refresh".into()),
        },
        "plan" => match arg.split_whitespace().collect::<Vec<&str>>().as_slice() {
            [] | ["status"] => Effect::Plan(PlanCommand::Status),
            ["on"] => Effect::Plan(PlanCommand::On),
            ["off"] => Effect::Plan(PlanCommand::Off),
            ["approve"] => Effect::Plan(PlanCommand::Approve),
            ["reject"] => Effect::Plan(PlanCommand::Reject(None)),
            ["reject", rest @ ..] => {
                Effect::Plan(PlanCommand::Reject(Some(rest.join(" ").to_string())))
            }
            _ => Effect::Say(
                "usage: /plan [status] | /plan on | /plan off | /plan approve | \
                 /plan reject [reason]"
                    .into(),
            ),
        },
        "model-config" | "model_config" | "modelconfig" => Effect::Configure(Target::Model),
        "web-config" | "web_config" | "webconfig" | "search-config" => {
            Effect::Configure(Target::Web)
        }
        "rebel-config" | "rebel_config" | "rebelconfig" => Effect::Configure(Target::Rebel),
        "rebel" => match arg.split_whitespace().collect::<Vec<&str>>().as_slice() {
            [] | ["on"] => Effect::Rebel(RebelCommand::On),
            ["off"] => Effect::Rebel(RebelCommand::Off),
            ["status"] => Effect::Rebel(RebelCommand::Status),
            _ => Effect::Say(
                "usage: /rebel | /rebel off | /rebel status\n\n\
                 `/rebel-config` is the other command - it chooses what Rebel Mode \
                 is allowed to override, and does not turn it on."
                    .into(),
            ),
        },
        "plugin-config" | "plugin_config" | "pluginconfig" | "plugins" => {
            Effect::Configure(Target::Plugin)
        }
        "config" | "settings" => Effect::Say(
            "Configuration lives in the CLI: `/model-config` for model providers \
             and API keys, `/web-config` for web search, `/rebel-config` for what \
             Rebel Mode may override, `/plugin-config` for how plugins run."
                .into(),
        ),
        "hooks" => match arg.split_whitespace().collect::<Vec<&str>>().as_slice() {
            [] | ["list"] => Effect::Hooks(HooksCommand::List),
            ["on", key] => Effect::Hooks(HooksCommand::On((*key).to_string())),
            ["off", key] => Effect::Hooks(HooksCommand::Off((*key).to_string())),
            ["reload"] => Effect::Hooks(HooksCommand::Reload),
            _ => Effect::Say(
                "usage: /hooks [list] | /hooks on <key> | /hooks off <key> | /hooks reload".into(),
            ),
        },
        "scoreboard" => Effect::Scoreboard,
        "clear" => Effect::Clear,
        "help" => Effect::Say(HELP.into()),
        "context" => match crate::context::settings::ContextCommand::parse(input.trim()) {
            Some(command) => Effect::Context(command),
            None => Effect::Say(
                "usage: /context [expand | on | off | pins | unpin <seq> | review]\n\
                 Bare `/context` shows live status; `/context expand` adds the receipt.\n\
                 `/context review` goes through your file cabinet."
                    .into(),
            ),
        },
        "memory" => match arg.split_whitespace().collect::<Vec<&str>>().as_slice() {
            [] | ["list"] => Effect::Memory(MemoryCommand::List),
            ["show" | "read", topic] => Effect::Memory(MemoryCommand::Show((*topic).to_string())),
            _ => Effect::Say("usage: /memory list | /memory show <topic>".into()),
        },
        "" => Effect::Say("Type a command after the slash.".into()),
        other => Effect::Say(nearest_slash(other)),
    }
}

fn nearest_slash(typed: &str) -> String {
    let declared = crate::cli::slash_commands();
    let near = declared
        .iter()
        .map(|name| name.trim_start_matches('/'))
        .find(|known| {
            let head = |word: &str| word.chars().take(3).collect::<Vec<char>>();
            let typed_head = head(typed);
            (typed_head.len() == 3 && typed_head == head(known)) || known.starts_with(typed)
        });
    match near {
        Some(known) => {
            format!("`/{typed}` is not a command. Did you mean `/{known}`? `/help` lists them all.")
        }
        None => format!("`/{typed}` is not a command. `/help` lists them all."),
    }
}

pub const HELP: &str = "\
Commands:
  /model [id]      switch the serving model
  /model-config    add a provider, endpoint and API key
  /web-config      choose a web search provider
  /rebel           turn Rebel Mode on (/rebel off, /rebel status)
  /rebel-config    choose what Rebel Mode may override\n  /plugin-config   see installed plugins and how each one runs
  /mode [name]     turn a mode on (stacks; /mode off <name>; /mode none clears)
  /agent [name]    switch agent
  /skills          list installed skills
  /skills expand <name>   add a skill's full summary to the conversation without invoking it
  /skills refresh  rebuild the skills index from what is installed now
  /<skill-name> [task]   invoke an installed skill, with an optional task
  /<author>/<name> [task]   invoke the copy of a skill that another copy shadows
  /context         context status (expand | on | off | pins | unpin <seq> | review)
  /context review  go through your file cabinet and clear what you choose
  /memory list     memory topics for this project (/memory show <topic> to read)
  /plan            plan approval status (on|off to toggle)
  /plan approve    approve the pending plan and unlock the ATTACK gate
  /plan reject [reason]   reject it; the gate rolls back to SCOPE
  /unlock          release the gate lock and a failure-recovery hold (same gate)
  /prompt          open the prompt library and paste a saved prompt
  /mcp-prompt <server> <name> [arg=value]   send an MCP server's prompt as your next message
  /mcp-auth <server>   store new credentials for an MCP server and connect it again
  /clear           drop this session's grants and its classification cache
  /hooks           what governs this session (on|off <key> to change, reload)
  /scoreboard      this project's metrics, with staleness
  /help            this list
  /end             end the session";

fn model(menu: &mut Menu, arg: &str) -> Effect {
    if menu.models.is_empty() {
        return Effect::Say("No models are configured. Add one with `resolute models add`.".into());
    }
    if arg.is_empty() {
        return Effect::Say(format!(
            "Models: {}\nServing: {}",
            menu.models.join(", "),
            menu.models
                .get(menu.model)
                .cloned()
                .unwrap_or_else(|| "none".into())
        ));
    }
    match resolve(&menu.models, arg) {
        Ok(index) => {
            menu.model = index;
            Effect::Say(format!("Model: {}", menu.models[index]))
        }
        Err(message) => Effect::Say(message),
    }
}

fn agent(menu: &mut Menu, arg: &str) -> Effect {
    if menu.agents.is_empty() {
        return Effect::Say("No agents are installed.".into());
    }
    let names: Vec<String> = menu.agents.iter().map(|a| a.name.clone()).collect();
    if arg.is_empty() {
        return Effect::Say(format!(
            "Agents: {}\nServing: {}",
            names.join(", "),
            names
                .get(menu.agent)
                .cloned()
                .unwrap_or_else(|| "none".into())
        ));
    }
    match resolve(&names, arg) {
        Ok(index) if index == menu.agent => {
            Effect::Say(format!("Agent: {} (already serving)", names[index]))
        }
        Ok(index) => Effect::SwitchAgent(names[index].clone()),
        Err(message) => Effect::Say(message),
    }
}

fn mode(menu: &mut Menu, installed: &[crate::modes::package::ModePackage], arg: &str) -> Effect {
    if arg.is_empty() {
        let available: Vec<&str> = installed.iter().map(|m| m.name.as_str()).collect();
        return Effect::Say(format!(
            "Modes: {}\nActive: {}",
            if available.is_empty() {
                "none installed".to_string()
            } else {
                available.join(", ")
            },
            if menu.active_modes.is_empty() {
                "none".to_string()
            } else {
                menu.active_modes.join(", ")
            }
        ));
    }

    if arg.eq_ignore_ascii_case("off") {
        return Effect::Say(format!(
            "`/mode off <name>` turns one mode off, and `/mode none` turns them all off. \
             Active: {}.",
            if menu.active_modes.is_empty() {
                "none".to_string()
            } else {
                menu.active_modes.join(", ")
            }
        ));
    }

    if arg.eq_ignore_ascii_case("none") {
        menu.active_modes.clear();
        menu.modes_from_default = false;
        return Effect::RebuildPrefix {
            text: "Modes cleared.".into(),
            change: Some(ModeChange {
                action: "clear".into(),
                mode: "*".into(),
                stack: Vec::new(),
            }),
        };
    }

    let names: Vec<String> = installed.iter().map(|m| m.name.clone()).collect();
    let turning_off = arg
        .split_once(' ')
        .filter(|(verb, _)| verb.eq_ignore_ascii_case("off"))
        .map(|(_, rest)| rest.trim())
        .filter(|_| !names.iter().any(|n| n.eq_ignore_ascii_case(arg)));
    let index = match resolve(&names, turning_off.unwrap_or(arg)) {
        Ok(index) => index,
        Err(message) => return Effect::Say(message),
    };
    let name = names[index].clone();

    if turning_off.is_some() && !menu.is_active(&name) {
        return Effect::Say(format!("Mode {name} is not on, so there is nothing to turn off."));
    }
    if menu.is_active(&name) && turning_off.is_none() {
        return Effect::Say(format!(
            "Mode {name} is already on. `/mode off {name}` turns it off."
        ));
    }
    if menu.is_active(&name) {
        menu.active_modes.retain(|m| m != &name);
        menu.modes_from_default = false;
        return Effect::RebuildPrefix {
            text: format!("Mode {name} off."),
            change: Some(ModeChange {
                action: "deactivate".into(),
                mode: name,
                stack: menu.active_modes.clone(),
            }),
        };
    }
    let Some(target) = installed.iter().find(|m| m.name == name) else {
        return Effect::Say(format!("Nothing matches `{arg}`."));
    };
    let active: Vec<crate::modes::package::ModePackage> = menu
        .active_modes
        .iter()
        .filter_map(|active| installed.iter().find(|m| &m.name == active))
        .cloned()
        .collect();

    use crate::modes::composition::{Activation, activate};
    match activate(target, &active) {
        Activation::HardReject { message, .. } => Effect::Say(message),
        Activation::NeedsResolution(prompt) => Effect::ModeConflict(Box::new(prompt)),
        Activation::Activate => {
            let set_aside = crate::modes::gates::GateState::cycle_set_aside(installed, &menu.active_modes, &name);
            menu.active_modes.push(name.clone());
            menu.modes_from_default = false;
            let text = match crate::modes::composition::declaration_warning(target) {
                Some(warning) => format!("{warning}\nMode {name} on."),
                None => format!("Mode {name} on."),
            };
            let text = match set_aside {
                Some(said) => format!("{text}\n{said}"),
                None => text,
            };
            Effect::RebuildPrefix {
                text,
                change: Some(ModeChange {
                    action: "activate".into(),
                    mode: name,
                    stack: menu.active_modes.clone(),
                }),
            }
        }
    }
}

fn skill_list(skills: &[crate::skills::manifest::SkillManifest]) -> String {
    if skills.is_empty() {
        return "No skills are installed.".into();
    }
    skills
        .iter()
        .map(|s| s.index_line.trim().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn mode_this_session_lacks(
    input: &str,
    installed: &[crate::modes::package::ModePackage],
    on_disk: &[String],
) -> Option<String> {
    let mut parts = input.trim().splitn(2, char::is_whitespace);
    if parts.next()?.trim_start_matches('/') != "mode" {
        return None;
    }
    let arg = parts.next().unwrap_or("").trim();
    let named = arg
        .split_once(' ')
        .filter(|(verb, _)| verb.eq_ignore_ascii_case("off"))
        .map_or(arg, |(_, rest)| rest.trim());
    let held = |name: &str| installed.iter().any(|m| m.name.eq_ignore_ascii_case(name));
    if named.is_empty() || held(arg) || held(named) {
        return None;
    }
    on_disk.iter().find(|name| name.eq_ignore_ascii_case(named)).map(|name| {
        format!(
            "Mode {name} was installed after this session started, so this session does not \
             have it and nothing was changed. A new session has it."
        )
    })
}

fn resolve(candidates: &[String], arg: &str) -> Result<usize, String> {
    if let Some(index) = candidates.iter().position(|c| c == arg) {
        return Ok(index);
    }
    let needle = arg.to_lowercase();
    let hits: Vec<usize> = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| c.to_lowercase().contains(&needle))
        .map(|(i, _)| i)
        .collect();
    match hits.len() {
        1 => Ok(hits[0]),
        0 => Err(format!("Nothing matches `{arg}`.")),
        _ => Err(format!(
            "`{arg}` matches {}. Be more specific.",
            hits.iter()
                .map(|i| candidates[*i].as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_mode_installed_after_the_session_started_is_named_and_not_matched_to_another() {
        let mut installed = crate::modes::builtin::packages();
        let held = installed[0].name.clone();
        let mut longer = installed[0].clone();
        longer.name = format!("code-{held}");
        installed.push(longer.clone());
        installed.retain(|m| m.name != held);
        let on_disk = vec![held.clone(), longer.name.clone()];

        let said = mode_this_session_lacks(&format!("/mode {held}"), &installed, &on_disk);
        assert!(said.as_deref().is_some_and(|s| s.contains(&held) && s.contains("installed after")), "{said:?}");
        assert!(mode_this_session_lacks(&format!("/mode off {held}"), &installed, &on_disk).is_some());
        assert_eq!(mode_this_session_lacks(&format!("/mode {}", longer.name), &installed, &on_disk), None);
        assert_eq!(mode_this_session_lacks("/mode nothing-of-the-kind", &installed, &on_disk), None);
        assert_eq!(mode_this_session_lacks("/model x", &installed, &on_disk), None);
    }

    use super::*;
    use crate::cli::ui::statusbar::ModeEntry;

    #[test]
    fn the_command_that_turns_rebel_mode_on_parses() {
        let mut menu = menu();
        for (input, want) in [
            ("/rebel", RebelCommand::On),
            ("/rebel on", RebelCommand::On),
            ("/rebel off", RebelCommand::Off),
            ("/rebel status", RebelCommand::Status),
        ] {
            match run(input, &mut menu, &[], &[]) {
                Effect::Rebel(got) => assert_eq!(got, want, "{input}"),
                other => panic!("{input} did not reach Rebel Mode: {other:?}"),
            }
        }

        assert!(matches!(
            run("/rebel-config", &mut menu, &[], &[]),
            Effect::Configure(Target::Rebel)
        ));
        assert!(matches!(
            run("/rebel maybe", &mut menu, &[], &[]),
            Effect::Say(_)
        ));
    }

    #[test]
    fn every_plan_verb_parses() {
        use crate::modes::sentinel;
        let mut menu = menu();
        for (input, want) in [
            ("/plan on", PlanCommand::On),
            ("/plan off", PlanCommand::Off),
            ("/plan approve", PlanCommand::Approve),
            ("/plan reject", PlanCommand::Reject(None)),
            ("/plan", PlanCommand::Status),
        ] {
            match run(input, &mut menu, &[], &[]) {
                Effect::Plan(got) => assert_eq!(got, want, "{input}"),
                other => panic!("{input} did not reach plan mode: {other:?}"),
            }
        }

        match run(
            "/plan reject the scope is far too broad",
            &mut menu,
            &[],
            &[],
        ) {
            Effect::Plan(PlanCommand::Reject(Some(reason))) => {
                assert_eq!(reason, "the scope is far too broad")
            }
            other => panic!("a reason was dropped: {other:?}"),
        }

        for command in sentinel::COMMANDS {
            assert!(
                matches!(run(command, &mut menu, &[], &[]), Effect::Plan(_)),
                "`{command}` is declared and it does not reach plan mode"
            );
        }
    }

    #[test]
    fn help_names_the_plan_commands() {
        let mut menu = menu();
        let Effect::Say(help) = run("/help", &mut menu, &[], &[]) else {
            panic!("/help said nothing")
        };
        assert!(help.contains("/plan"), "{help}");
        assert!(help.contains("/plan approve"), "{help}");
    }

    fn product_half(whole: &str) -> String {
        crate::reachability::strip_test_blocks(whole)
    }

    fn menu() -> Menu {
        Menu::new(
            vec![
                ModeEntry::new("Deep Reasoning", &[]),
                ModeEntry::new("Stealth", &["Rebel"]),
                ModeEntry::new("Rebel", &["Stealth"]),
            ],
            vec!["z-ai/glm-5.2".into(), "x-ai/grok-4.5".into()],
            vec![crate::cli::ui::statusbar::AgentEntry::new("Minuteman")],
        )
    }

    fn modes() -> Vec<crate::modes::package::ModePackage> {
        ["Deep Reasoning", "Stealth", "Rebel"]
            .iter()
            .map(|n| crate::modes::package::ModePackage {
                name: (*n).to_string(),
                version: "1".into(),
                summary: String::new(),
                license: "MIT".into(),
                layer_full: format!("{n} LAYER"),
                layer_compact: None,
                sampling: Default::default(),
                policy: Default::default(),
                conflicts: if *n == "Stealth" {
                    vec!["Rebel".into()]
                } else if *n == "Rebel" {
                    vec!["Stealth".into()]
                } else {
                    vec![]
                },
                fragments: vec![],
                touched_fields: vec![],
                classifier: Default::default(),
                context_management: Default::default(),
                fallback: crate::gateway::fallback::ModeOverride::None,
            })
            .collect()
    }

    fn go(m: &mut Menu, input: &str) -> Effect {
        run(input, m, &modes(), &[])
    }

    #[test]
    fn every_mode_form_the_shipped_copy_names_is_one_the_parser_acts_on() {
        let installed = crate::modes::builtin::packages();
        assert!(
            !installed.is_empty(),
            "the binary ships no mode, so this proves nothing"
        );
        let conflict = crate::modes::package::conflict_message("other", &installed[0].name);
        let sources: Vec<(&str, String)> = vec![
            ("src/cli/slash.rs", product_half(include_str!("slash.rs"))),
            (
                "src/cli/catalog_cmd.rs",
                product_half(include_str!("catalog_cmd.rs")),
            ),
            (
                "src/modes/package.rs",
                product_half(include_str!("../modes/package.rs")),
            ),
            (
                "src/modes/composition.rs",
                product_half(include_str!("../modes/composition.rs")),
            ),
            (
                "docs/manual.md",
                include_str!("../../docs/manual.md").to_string(),
            ),
            (
                "docs/quickstart.md",
                include_str!("../../docs/quickstart.md").to_string(),
            ),
            (
                "README.md",
                include_str!("../../../../README.md").to_string(),
            ),
            ("the conflict refusal", conflict.clone()),
        ];

        let mut forms: Vec<(&str, String)> = Vec::new();
        for (where_, body) in sources {
            for (offset, _) in body.match_indices("/mode ") {
                let rest = &body[offset + "/mode ".len()..];
                let in_a_span = body[..offset].ends_with('`');
                let form = if in_a_span {
                    let end = rest
                        .find('`')
                        .unwrap_or_else(|| panic!("{where_} opens a code span it never closes"));
                    rest[..end].trim().to_string()
                } else {
                    let word: String = rest
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                        .collect();
                    match rest[word.len()..].trim_start().starts_with('<') {
                        true => format!("{word} <"),
                        false => word,
                    }
                };
                if form.is_empty() || form.contains('<') || form.contains('[') || form.contains('{')
                {
                    continue;
                }
                forms.push((where_, form));
            }
        }
        assert!(
            forms.iter().any(|(_, word)| word != "none"),
            "every form found was `none`, which never reaches the matcher, so this \
             proves nothing about a mode name"
        );

        let menu = Menu::new(
            installed
                .iter()
                .map(|package| ModeEntry::new(&package.name, &[]))
                .collect(),
            vec!["z-ai/glm-5.2".into()],
            vec![crate::cli::ui::statusbar::AgentEntry::new("Minuteman")],
        );

        for (where_, word) in forms {
            let mut m = menu.clone();
            if let Some(name) = word.strip_prefix("off ") {
                let on = run(&format!("/mode {name}"), &mut m, &installed, &[]);
                assert!(matches!(on, Effect::RebuildPrefix { .. }), "{where_}: `{name}` could not be turned on to turn off: {on:?}");
            }
            let said = run(&format!("/mode {word}"), &mut m, &installed, &[]);
            assert!(
                matches!(said, Effect::RebuildPrefix { .. }),
                "{where_} tells the operator to type `/mode {word}`, and the parser does \
                 not act on it: {said:?}"
            );
        }
    }

    #[test]
    fn off_on_its_own_says_how_to_turn_a_mode_off() {
        let mut m = menu();
        go(&mut m, "/mode Deep Reasoning");
        let Effect::Say(said) = go(&mut m, "/mode off") else {
            panic!("`/mode off` on its own did something other than say how to turn a mode off");
        };
        assert!(
            said.contains("/mode off <name>") && said.contains("/mode none") && said.contains("Deep Reasoning"),
            "{said}"
        );
        assert_eq!(m.active_modes, vec!["Deep Reasoning".to_string()], "`/mode off` on its own changed the modes");
    }

    #[test]
    fn a_mode_is_turned_off_only_with_off() {
        let mut m = menu();
        go(&mut m, "/mode Deep Reasoning");
        assert_eq!(m.active_modes, vec!["Deep Reasoning".to_string()]);

        let Effect::Say(refusal) = go(&mut m, "/mode off Stealth") else {
            panic!("`/mode off` on a mode that is not on did something other than say so");
        };
        assert!(refusal.contains("not on"), "{refusal}");
        assert_eq!(
            m.active_modes,
            vec!["Deep Reasoning".to_string()],
            "`/mode off` turned on a mode that was off"
        );

        assert!(matches!(
            go(&mut m, "/mode off Deep Reasoning"),
            Effect::RebuildPrefix { .. }
        ));
        assert!(m.active_modes.is_empty(), "`/mode off` left the mode on");

        go(&mut m, "/mode Deep Reasoning");
        let Effect::Say(said) = go(&mut m, "/mode Deep Reasoning") else {
            panic!("naming a mode that is already on did something other than say so");
        };
        assert!(said.contains("already on") && said.contains("/mode off"), "{said}");
        assert_eq!(
            m.active_modes,
            vec!["Deep Reasoning".to_string()],
            "naming an active mode turned it off"
        );
        go(&mut m, "/mode off Deep Reasoning");

        go(&mut m, "/mode Stealth");
        go(&mut m, "/mode none");
        assert!(m.active_modes.is_empty(), "`/mode none` left the stack up");
    }

    #[test]
    fn slash_model_writes_the_same_state_the_menu_does() {
        let mut m = menu();
        go(&mut m, "/model grok");
        assert_eq!(m.models[m.model], "x-ai/grok-4.5");
    }

    #[test]
    fn an_ambiguous_shortening_is_refused_not_guessed() {
        let mut m = Menu::new(
            vec![],
            vec!["a/grok-4.3".into(), "a/grok-4.5".into()],
            vec![],
        );
        let before = m.model;
        let effect = run("/model grok", &mut m, &modes(), &[]);
        assert!(matches!(effect, Effect::Say(ref s) if s.contains("Be more specific")));
        assert_eq!(m.model, before, "an ambiguous match changed the model");
    }

    #[test]
    fn slash_mode_stacks_and_toggles_and_asks_for_a_rebuild() {
        let mut m = menu();
        assert!(matches!(
            go(&mut m, "/mode Deep Reasoning"),
            Effect::RebuildPrefix { .. }
        ));
        assert!(m.is_active("Deep Reasoning"));
        go(&mut m, "/mode Stealth");
        assert!(m.is_active("Deep Reasoning") && m.is_active("Stealth"));
        go(&mut m, "/mode off Deep Reasoning");
        assert!(!m.is_active("Deep Reasoning"));
    }

    #[test]
    fn every_mode_toggle_carries_the_declared_event() {
        let mut m = menu();

        let Effect::RebuildPrefix { change, .. } = go(&mut m, "/mode Deep Reasoning") else {
            panic!("activating a mode must ask for a rebuild");
        };
        let change = change.expect("an activation must be logged");
        assert_eq!(change.action, "activate");
        assert_eq!(change.mode, "Deep Reasoning");
        assert_eq!(change.stack, vec!["Deep Reasoning".to_string()]);

        let Effect::RebuildPrefix { change, .. } = go(&mut m, "/mode Stealth") else {
            panic!("stacking must ask for a rebuild");
        };
        assert_eq!(
            change.expect("an activation must be logged").stack,
            vec!["Deep Reasoning".to_string(), "Stealth".to_string()]
        );

        let Effect::RebuildPrefix { change, .. } = go(&mut m, "/mode off Deep Reasoning") else {
            panic!("turning a mode off must ask for a rebuild");
        };
        let change = change.expect("a deactivation must be logged");
        assert_eq!(change.action, "deactivate");
        assert_eq!(change.stack, vec!["Stealth".to_string()]);

        let Effect::RebuildPrefix { change, .. } = go(&mut m, "/mode none") else {
            panic!("clearing must ask for a rebuild");
        };
        let change = change.expect("a clear must be logged");
        assert_eq!(change.action, "clear");
        assert_eq!(change.mode, "*");
        assert!(change.stack.is_empty());
    }

    #[test]
    fn a_refused_mode_change_writes_no_event() {
        let mut m = menu();
        go(&mut m, "/mode Stealth");
        assert!(matches!(go(&mut m, "/mode Rebel"), Effect::Say(_)));
    }

    #[test]
    fn a_conflicting_mode_is_refused_by_the_same_rule_the_menu_uses() {
        let mut m = menu();
        go(&mut m, "/mode Stealth");
        let effect = go(&mut m, "/mode Rebel");
        assert!(matches!(effect, Effect::Say(ref s) if s.contains("conflicts")));
        assert!(!m.is_active("Rebel"));
    }

    #[test]
    fn the_refusal_is_the_declared_wording_when_composition_answers_it() {
        let mut m = menu();
        go(&mut m, "/mode Stealth");
        let Effect::Say(message) = go(&mut m, "/mode Rebel") else {
            panic!("should refuse");
        };
        assert!(message.contains("/mode off Stealth"), "{message}");
    }

    #[test]
    fn two_modes_setting_the_same_field_ask_rather_than_stacking_silently() {
        let mut installed = modes();
        for package in installed.iter_mut() {
            if package.name == "Deep Reasoning" || package.name == "Stealth" {
                package.touched_fields = vec!["temperature".into()];
                package.sampling.temperature = Some(if package.name == "Deep Reasoning" {
                    0.2
                } else {
                    0.8
                });
            }
        }
        let mut m = menu();
        assert!(matches!(
            run("/mode Deep Reasoning", &mut m, &installed, &[]),
            Effect::RebuildPrefix { .. }
        ));
        let effect = run("/mode Stealth", &mut m, &installed, &[]);
        let Effect::ModeConflict(prompt) = effect else {
            panic!("a second mode setting temperature must ask");
        };
        assert_eq!(prompt.target_mode, "Stealth");
        assert_eq!(prompt.conflicting_mode, "Deep Reasoning");
        assert_eq!(prompt.overlapping_fields[0].field, "temperature");
        assert_eq!(prompt.overlapping_fields[0].target_value, "0.8");
        assert_eq!(prompt.overlapping_fields[0].active_value, "0.2");
        assert!(
            !m.is_active("Stealth"),
            "the mode stacked before the answer"
        );
    }

    #[test]
    fn a_mode_that_sets_a_field_without_declaring_it_activates_with_a_warning() {
        let mut installed = modes();
        installed[0].sampling.temperature = Some(0.4);
        let mut m = menu();
        let Effect::RebuildPrefix { text, .. } =
            run("/mode Deep Reasoning", &mut m, &installed, &[])
        else {
            panic!("a thin declaration must not refuse the activation");
        };
        assert!(text.contains("may miss overlaps"), "{text}");
        assert!(m.is_active("Deep Reasoning"));
    }

    #[test]
    fn mode_none_clears_and_rebuilds() {
        let mut m = menu();
        go(&mut m, "/mode Deep Reasoning");
        assert!(matches!(
            go(&mut m, "/mode none"),
            Effect::RebuildPrefix { .. }
        ));
        assert!(m.active_modes.is_empty());
    }

    #[test]
    fn bare_commands_report_state_without_changing_it() {
        let mut m = menu();
        let before = m.model;
        assert!(matches!(go(&mut m, "/model"), Effect::Say(ref s) if s.contains("Serving")));
        assert!(matches!(go(&mut m, "/mode"), Effect::Say(ref s) if s.contains("Active")));
        assert_eq!(m.model, before);
    }

    #[test]
    fn slash_agent_is_the_drawers_second_door() {
        let mut m = menu();
        m.agents
            .push(crate::cli::ui::statusbar::AgentEntry::new("Scout"));

        assert!(matches!(go(&mut m, "/agent"), Effect::Say(ref s)
            if s.contains("Minuteman") && s.contains("Serving")));
        assert_eq!(
            go(&mut m, "/agent Scout"),
            Effect::SwitchAgent("Scout".into())
        );
        assert!(matches!(go(&mut m, "/agent Minuteman"), Effect::Say(ref s)
            if s.contains("already serving")));
        assert!(matches!(go(&mut m, "/agent nobody"), Effect::Say(_)));
    }

    #[test]
    fn end_ends() {
        let mut m = menu();
        assert_eq!(go(&mut m, "/end"), Effect::End);
    }

    #[test]
    fn an_unknown_command_names_itself_and_points_at_the_list() {
        let mut m = menu();
        let Effect::Say(reply) = go(&mut m, "/nonsense") else {
            panic!("an unknown command did not answer")
        };
        assert!(reply.contains("/nonsense"), "{reply}");
        assert!(reply.contains("/help"), "{reply}");
        assert!(
            !reply.contains("switch the serving model"),
            "the whole list is shown: {reply}"
        );
    }

    #[test]
    fn the_suggestion_is_drawn_from_the_list_the_session_declares() {
        let declared = crate::cli::slash_commands();
        assert!(
            declared.len() >= 19,
            "only {} commands were declared, so this walk reads the wrong list",
            declared.len()
        );
        let mut offered = 0usize;
        for command in &declared {
            let bare = command.trim_start_matches('/');
            let typed = format!("{bare}zz");
            let mut m = menu();
            let Effect::Say(reply) = go(&mut m, &format!("/{typed}")) else {
                continue;
            };
            if !reply.contains("is not a command") {
                continue;
            }
            offered += 1;
            assert!(
                declared
                    .iter()
                    .any(|known| reply.contains(&format!("`{known}`"))),
                "`/{typed}` is answered with a name that is not one of the commands \
                 this session declares, so a second list decides what an operator is \
                 offered: {reply}"
            );
        }
        assert_eq!(
            offered,
            declared.len(),
            "only {offered} of {} near misses were answered with a suggestion, so \
             this walk asserts over a handful of them",
            declared.len()
        );
    }

    #[test]
    fn a_command_the_session_does_not_declare_is_never_offered() {
        let mut m = menu();
        let Effect::Say(reply) = go(&mut m, "/zzzz") else {
            panic!("an unknown command did not answer")
        };
        assert!(
            reply.contains("`/help` lists them all"),
            "a name nothing declares is answered with a suggestion: {reply}"
        );
    }

    #[test]
    fn a_near_miss_is_named() {
        let mut m = menu();
        let Effect::Say(reply) = go(&mut m, "/mem") else {
            panic!("an unknown command did not answer")
        };
        assert!(reply.contains("/memory"), "{reply}");
    }

    #[test]
    fn every_declared_slash_command_is_in_the_help() {
        for name in crate::cli::slash_commands() {
            assert!(
                HELP.contains(name),
                "`{name}` is declared and /help does not name it"
            );
        }
    }
}
