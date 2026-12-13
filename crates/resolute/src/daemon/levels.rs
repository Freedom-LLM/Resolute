use super::protocol::{Answer, ClientMessage, McpAction};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Read,
    Write,
    Admin,
}

impl Level {
    pub const ALL: &'static [Level] = &[Level::Read, Level::Write, Level::Admin];

    pub fn as_str(self) -> &'static str {
        match self {
            Level::Read => "read",
            Level::Write => "write",
            Level::Admin => "admin",
        }
    }

    pub fn parse(raw: &str) -> Option<Level> {
        Level::ALL.iter().copied().find(|level| level.as_str() == raw.trim())
    }

}

pub const WRITE_SETTINGS: &[&str] = &[
    "display.",
    "paste_collapse_threshold",
    "paste_collapse_char_threshold",
    "context_management.",
    "memory.",
    "skills.",
    "reporting.",
    "scan.",
    "model_timeout_sec",
    "model_max_retries",
    "event_payload_inline_threshold_bytes",
];

pub fn a_setting_needs(key: &str) -> Level {
    let work = WRITE_SETTINGS.iter().any(|held| match held.strip_suffix('.') {
        Some(table) => key.strip_prefix(table).is_some_and(|rest| rest.starts_with('.')),
        None => key == *held,
    });
    if work { Level::Write } else { Level::Admin }
}

pub const SCHEDULE_DELETE_KIND: &str = "schedule_delete";

pub const NETWORK_REACH_KIND: &str = "network_reach";


pub const AUTOMATIONS: &str = "automations";

pub const READ_STORE_ACTIONS: &[&str] = &[
    "list", "get", "search", "favorites", "categories", "read", "folders", "runs", "deliveries", "due",
    "schedule.compose", "between", "day", "next", "reminders", "notices",
];

pub fn a_store_action_needs(store: &str, action: &str) -> Level {
    if action == "delete" || action.ends_with(".delete") {
        Level::Admin
    } else if READ_STORE_ACTIONS.contains(&action) {
        Level::Read
    } else if [AUTOMATIONS, crate::daemon::smart_devices::STORE, crate::memory::identity::STORE].contains(&store) {
        Level::Admin
    } else {
        Level::Write
    }
}

pub fn level_needed(message: &ClientMessage) -> Level {
    match message {
        ClientMessage::AgentWake { .. } => Level::Admin,
        ClientMessage::SessionStart { .. } => Level::Write,
        ClientMessage::SessionAttach { .. } => Level::Read,
        ClientMessage::Input { .. } => Level::Write,
        ClientMessage::Answer { .. } => Level::Write,
        ClientMessage::Keys { .. } => Level::Write,
        ClientMessage::Resize { .. } => Level::Read,
        ClientMessage::PermDecide { answer, .. } => match answer {
            Answer::Deny => Level::Read,
            Answer::Once => Level::Write,
            Answer::Session | Answer::Folder | Answer::Always => Level::Admin,
        },
        ClientMessage::Detach { .. } => Level::Read,
        ClientMessage::TurnStop { .. } => Level::Write,
        ClientMessage::ControlTake { .. } => Level::Write,
        ClientMessage::End { .. } => Level::Write,
        ClientMessage::Kill { .. } => Level::Write,
        ClientMessage::GrantRevoke { .. } => Level::Write,
        ClientMessage::McpReconnect { .. } => Level::Write,
        ClientMessage::Modes { .. } => Level::Read,
        ClientMessage::RebelOn { .. } => Level::Admin,
        ClientMessage::ModeSet { mode, activate, .. } => {
            if *activate && mode == crate::session::chosen::REBEL_MODE {
                Level::Admin
            } else {
                Level::Write
            }
        }
        ClientMessage::ChronicleSteps { .. } => Level::Read,
        ClientMessage::ChronicleEvent { .. } => Level::Read,
        ClientMessage::SessionEvents { .. } => Level::Read,
        ClientMessage::SessionGrants { .. } => Level::Read,
        ClientMessage::Plugins => Level::Read,
        ClientMessage::Skills => Level::Read,
        ClientMessage::Waiting => Level::Read,
        ClientMessage::Canaries => Level::Read,
        ClientMessage::CanaryAct { .. } => Level::Write,
        ClientMessage::Projects => Level::Read,
        ClientMessage::ProjectBoard { .. } => Level::Read,
        ClientMessage::ProjectReport { .. } => Level::Read,
        ClientMessage::ProjectLog { .. } => Level::Read,
        ClientMessage::ProjectSettings { .. } => Level::Read,
        ClientMessage::ProjectAdd { .. } => Level::Write,
        ClientMessage::ProjectAssign { .. } => Level::Write,
        ClientMessage::ProjectCheck { .. } => Level::Write,
        ClientMessage::ProjectNote { .. } => Level::Write,
        ClientMessage::ProjectAsk { .. } => Level::Write,
        ClientMessage::ProjectCreate { .. } => Level::Write,
        ClientMessage::ProjectCoordinator { .. } => Level::Write,
        ClientMessage::ProjectClose { .. } => Level::Write,
        ClientMessage::ProjectReopen { .. } => Level::Write,
        ClientMessage::ProjectRemove { .. } => Level::Write,
        ClientMessage::ProjectDeletePlan { .. } => Level::Read,
        ClientMessage::ProjectDelete { .. } => Level::Admin,
        ClientMessage::ProjectMove { .. } => Level::Admin,
        ClientMessage::ProjectCopyNew { .. } => Level::Write,
        ClientMessage::ProjectAccept { .. } => Level::Admin,
        ClientMessage::ProjectSettingSet { key, .. } => a_setting_needs(key),
        ClientMessage::CheckDirectory { .. } => Level::Write,
        ClientMessage::Providers => Level::Read,
        ClientMessage::Models => Level::Read,
        ClientMessage::ModelCatalog { .. } => Level::Admin,
        ClientMessage::ModelAdd(_) => Level::Admin,
        ClientMessage::ModelSet { .. } => Level::Write,
        ClientMessage::Agents => Level::Read,
        ClientMessage::AgentSharedMemory { .. } => Level::Admin,
        ClientMessage::ChatAnswering { .. } => Level::Admin,
        ClientMessage::AutomationTest { .. } => Level::Admin,
        ClientMessage::ForgetSession { .. } => Level::Admin,
        ClientMessage::PinSession { .. } => Level::Write,
        ClientMessage::RenameSession { .. } => Level::Write,
        ClientMessage::AttachFile { .. } => Level::Write,
        ClientMessage::Settings { .. } => Level::Read,
        ClientMessage::SettingSet { key, .. } | ClientMessage::SettingSetList { key, .. } => a_setting_needs(key),
        ClientMessage::SecretSet { .. } | ClientMessage::PlatformPair { .. } | ClientMessage::PlatformPairStatus { .. } | ClientMessage::PlatformUnpair { .. } => Level::Admin,
        ClientMessage::DeployTargets => Level::Read,
        ClientMessage::Deploy { platform, .. } => {
            if platform.starts_with(super::deploy::A_DEVICE) {
                Level::Write
            } else {
                Level::Admin
            }
        }
        ClientMessage::BackupStatus => Level::Admin,
        ClientMessage::BackupNow | ClientMessage::BackupConfigure { .. } => Level::Admin,
        ClientMessage::UpdateStatus => Level::Read,
        ClientMessage::UpdateInstall => Level::Admin,
        ClientMessage::ProviderReach { .. } => Level::Write,
        ClientMessage::ProviderSave { .. } => Level::Admin,
        ClientMessage::List { .. } => Level::Read,
        ClientMessage::Latest { .. } => Level::Read,
        ClientMessage::Status { .. } => Level::Read,
        ClientMessage::Version => Level::Read,
        ClientMessage::DaemonStatus => Level::Read,
        ClientMessage::AgentSessions { .. } => Level::Read,
        ClientMessage::Dashboard => Level::Read,
        ClientMessage::McpNetwork { .. } => Level::Admin,
        ClientMessage::Mcp { action } => match action {
            McpAction::Status | McpAction::Clients => Level::Read,
            McpAction::Start | McpAction::Stop | McpAction::ReloadTokens => Level::Admin,
        },
        ClientMessage::StoreCall { store, action, .. } => a_store_action_needs(store, action),
    }
}

pub fn level_in_context(message: &ClientMessage, home: &std::path::Path, broker: &super::perm::Broker) -> Level {
    let plain = level_needed(message);
    match message {
        ClientMessage::PermDecide { session_id, call_id, answer: Answer::Once, .. } => {
            let widening = broker.outstanding(session_id).iter().any(|pending| {
                &pending.call_id == call_id
                    && (pending.kind == crate::cli::ui::permission::WAIVER_KIND || pending.kind == CATASTROPHIC_KIND || pending.kind == crate::security::host_key_trust::KIND || pending.kind == SCHEDULE_DELETE_KIND)
            });
            if widening { Level::Admin } else { plain }
        }
        ClientMessage::ProviderReach { base_url, .. } => {
            let config = crate::config::load_for_the_daemon(home).ok();
            if super::models::an_address_you_configured(config.as_ref(), base_url) { plain } else { Level::Admin }
        }
        ClientMessage::ModeSet { mode, activate, .. } => a_mode_switch_needs(&crate::storage::Layout::at(home), mode, *activate),
        ClientMessage::SessionStart { asked, resume, .. } => {
            let reads = if asked.yes_fs_read.is_empty() { plain } else { Level::Admin };
            let runs_under = asked.mode.clone().or_else(|| the_mode_its_agent_declares(home, asked, resume.as_deref()).map(|(_, mode)| mode));
            let mode = runs_under.as_ref().map_or(plain, |named| a_mode_turned_on_needs(home, named));
            plain.max(reads).max(mode)
        }
        _ => plain,
    }
}

fn a_mode_turned_on_needs(home: &std::path::Path, named: &str) -> Level {
    crate::context::load::modes(&crate::storage::Layout::at(home)).iter()
        .find(|held| held.name == named).map_or(Level::Admin, |held| mode_effect_needs(held, true))
}

fn the_mode_its_agent_declares(home: &std::path::Path, asked: &crate::daemon::protocol::Asked, resume: Option<&str>) -> Option<(String, String)> {
    let layout = crate::storage::Layout::at(home);
    let name = match resume {
        Some(id) => crate::session::chosen::the_agent_a_resume_runs_as(&layout, id, asked.agent.as_deref()).ok().flatten(),
        None => asked.agent.clone(),
    }?;
    let mode = crate::agents::builtin::known(&layout).into_iter().find(|agent| agent.name == name)?.runtime.declared_mode()?.to_string();
    Some((name, mode))
}

pub fn what_a_start_is_refused_for(message: &ClientMessage, home: &std::path::Path) -> Option<String> {
    let ClientMessage::SessionStart { asked, resume, .. } = message else { return None };
    if asked.mode.is_some() { return None; }
    an_agent_mode_needing_admin(home, asked, resume.as_deref())
}

pub fn what_a_pickup_is_refused_for(home: &std::path::Path, session_id: &str) -> Option<String> {
    an_agent_mode_needing_admin(home, &crate::daemon::protocol::Asked::default(), Some(session_id))
}

fn an_agent_mode_needing_admin(home: &std::path::Path, asked: &crate::daemon::protocol::Asked, resume: Option<&str>) -> Option<String> {
    let (agent, mode) = the_mode_its_agent_declares(home, asked, resume)?;
    (a_mode_turned_on_needs(home, &mode) == Level::Admin).then(|| format!("starting agent `{agent}`, whose manifest runs it in the mode `{mode}`,"))
}

pub(crate) fn mode_effect_needs(mode: &crate::modes::package::ModePackage, activate: bool) -> Level {
    let loosens = if activate { mode.classifier.trust_read_verdicts } else { mode.classifier.force_prompt_unmatched || mode.classifier.disable_allowlist };
    if (activate && mode.name == crate::session::chosen::REBEL_MODE) || loosens { Level::Admin } else { Level::Write }
}

pub(crate) fn a_mode_switch_needs(layout: &crate::storage::Layout, mode: &str, activate: bool) -> Level {
    let plain = if activate && mode == crate::session::chosen::REBEL_MODE { Level::Admin } else { Level::Write };
    crate::context::load::modes(layout).iter().find(|held| held.name == mode).map_or(plain, |held| mode_effect_needs(held, activate))
}

pub(crate) fn typed_line_needs(text: &str, menu: &crate::cli::ui::statusbar::Menu, modes: &[crate::modes::package::ModePackage]) -> Level {
    if !text.trim_start().starts_with('/') { return Level::Write; }
    let mut proposed = menu.clone();
    use crate::cli::slash::{Effect, HooksCommand, RebelCommand};
    match crate::cli::slash::run(text, &mut proposed, modes, &[]) {
        Effect::Rebel(RebelCommand::Status | RebelCommand::Off) => Level::Write,
        Effect::Configure(_) | Effect::McpAuth(_) | Effect::Rebel(RebelCommand::On) => Level::Admin,
        Effect::Hooks(HooksCommand::On(key) | HooksCommand::Off(key)) => a_setting_needs(&format!("hooks.builtin.{key}")),
        Effect::Hooks(HooksCommand::List | HooksCommand::Reload) => Level::Write,
        Effect::RebuildPrefix { change: Some(change), .. } => match change.action.as_str() {
            "activate" | "deactivate" => modes.iter().find(|mode| mode.name == change.mode).map_or(Level::Admin, |mode| mode_effect_needs(mode, change.action == "activate")),
            "clear" => if modes.iter().any(|mode| menu.active_modes.contains(&mode.name) && mode_effect_needs(mode, false) == Level::Admin) { Level::Admin } else { Level::Write },
            _ => Level::Admin,
        },
        Effect::ModeConflict(prompt) => modes.iter().find(|mode| mode.name == prompt.target_mode).map_or(Level::Admin, |mode| mode_effect_needs(mode, true)),
        Effect::Say(_) | Effect::RebuildPrefix { change: None, .. } | Effect::End | Effect::SwitchAgent(_) | Effect::Unlock(_) | Effect::Scoreboard | Effect::Clear | Effect::Prompts | Effect::Context(_) | Effect::Memory(_) | Effect::Skill(_) | Effect::Plan(_) | Effect::McpPrompt(_) => Level::Write,
    }
}

pub const CATASTROPHIC_KIND: &str = "catastrophic";

fn done_on_the_machine_with(what: &str) -> Option<&'static str> {
    match what.trim_matches('`') {
        "adding a model" | "model.add" => Some("`resolute models add --backend <provider> --id <id>`"),
        "changing the list of devices" => Some("`resolute devices approve <code>`, `resolute devices revoke <id>` or `resolute devices lift`"),
        "setting.set" => Some("`resolute config set <key> <value>`"),
        _ => None,
    }
}

fn or_on_the_machine(needed: Level, what: &str) -> String {
    match (needed, done_on_the_machine_with(what)) {
        (Level::Admin, Some(command)) => format!(" The owner can also run {command} on the machine Resolute runs on, for example over ssh."),
        _ => String::new(),
    }
}

pub fn refused_away_for(needed: Level, what: &str) -> String {
    format!(
        "The operator must unlock an approved dashboard with the user password before {what}. Every approved browser has full access after unlock.{} The manual explains device approval under \"When a device needs a higher level\".",
        or_on_the_machine(needed, what)
    )
}

pub fn refused_for(_level: Level, needed: Level, what: &str) -> String {
    format!(
        "This connection is not authorized for {what}. The operator can do this from an approved dashboard unlocked with the user password.{} The manual explains device approval under \"When a device needs a higher level\".",
        or_on_the_machine(needed, what)
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn device_tiers_and_session_identity_changes_require_admin() {
        use super::{Level, a_store_action_needs};
        for (store, writes, reads) in [
            (crate::daemon::smart_devices::STORE, &["add", "remove"][..], &["list"][..]),
            (crate::memory::identity::STORE, &["set"][..], &["get"][..]),
        ] {
            for (actions, expected) in [(reads, Level::Read), (writes, Level::Admin)] {
                for action in actions {
                    assert_eq!(a_store_action_needs(store, action), expected, "{store}.{action}");
                    let request = super::ClientMessage::StoreCall {
                        store: store.into(), action: (*action).into(), args: Default::default(),
                    };
                    assert_eq!(super::level_needed(&request), expected, "routed {store}.{action}");
                }
            }
        }
        assert_eq!(a_store_action_needs("notes", "save"), Level::Write);
    }

    #[test]
    fn an_admin_refusal_names_the_command_that_does_the_same_on_the_machine() {
        use super::{Level, refused_away_for, refused_for};
        let shapes: [(&str, &str); 4] = [
            ("adding a model", "`resolute models add --backend <provider> --id <id>`"),
            ("`model.add`", "`resolute models add --backend <provider> --id <id>`"),
            ("changing the list of devices", "`resolute devices approve <code>`"),
            ("`setting.set`", "`resolute config set <key> <value>`"),
        ];
        for (what, command) in shapes {
            for refused in [refused_away_for(Level::Admin, what), refused_for(Level::Write, Level::Admin, what), refused_for(Level::Read, Level::Admin, what)] {
                assert!(refused.contains(command) && refused.contains("over ssh"), "an Admin refusal of {what} does not name {command} on the machine: {refused}");
                assert!(refused.trim_end().ends_with("under \"When a device needs a higher level\"."), "the manual pointer is no longer the last sentence: {refused}");
            }
        }
        for refused in [refused_away_for(Level::Admin, "`session.start`"), refused_for(Level::Read, Level::Write, "adding a model")] {
            assert!(!refused.contains("over ssh"), "a refusal names a command for an act that has none, or for one below Admin: {refused}");
        }
    }

    #[test]
    fn every_write_setting_is_a_reviewed_schema_leaf() {
        fn walk(fields: &[crate::config::schema::Field], prefix: &str, keys: &mut Vec<String>) {
            for field in fields {
                let key = if prefix.is_empty() { field.key.to_string() } else { format!("{prefix}.{}", field.key) };
                match &field.ty {
                    crate::config::schema::Ty::Table(children) => walk(children, &key, keys),
                    _ if super::a_setting_needs(&key) == super::Level::Write => keys.push(key),
                    _ => {}
                }
            }
        }
        let reviewed = ["display.line_numbers", "display.code_theme", "display.follow_the_latest", "display.chat_font", "display.chat_size", "display.theme", "display.color", "context_management.enabled", "context_management.force_prune_turns", "context_management.pin_threshold", "context_management.pin_budget", "context_management.pin_share", "context_management.retrieval_budget", "context_management.tool_output_trim_chars", "context_management.file_cabinet_notify_bytes", "memory.index_char_limit", "memory.topic_char_limit", "skills.slot_budget", "reporting.enabled", "scan.analyzers", "paste_collapse_threshold", "paste_collapse_char_threshold", "model_timeout_sec", "model_max_retries", "event_payload_inline_threshold_bytes"];
        let mut actual = Vec::new();
        walk(crate::config::schema::ROOT, "", &mut actual);
        let actual: std::collections::BTreeSet<_> = actual.into_iter().collect();
        let reviewed: std::collections::BTreeSet<_> = reviewed.into_iter().map(str::to_string).collect();
        assert_eq!(actual, reviewed, "a schema leaf under a Write permission needs an explicit review");
    }

    #[test]
    fn every_store_action_has_a_reviewed_destructive_verdict() {
        use crate::storage::stores::Store;
        let reviewed: &[(Store, &[(&str, bool)])] = &[
            (Store::Prompts, &[("list",false),("get",false),("create",false),("update",false),("delete",true),("search",false),("favorites",false),("favorite",false),("use",false),("categories",false),("category.rename",false),("category.delete",true)]),
            (Store::Notes, &[("list",false),("read",false),("save",false),("create",false),("delete",true),("move",false),("search",false),("folders",false),("folder.create",false),("folder.delete",true)]),
            (Store::Automations, &[("list",false),("get",false),("create",false),("update",false),("delete",true),("enable",false),("runs",false),("due",false),("schedule.compose",false),("deliveries",false)]),
            (Store::Schedule, &[("list",false),("get",false),("create",false),("update",false),("delete",true),("between",false),("day",false),("next",false),("reminders",false),("notices",false),("confirm",false),("ignore",false),("snooze",false)]),
        ];
        for store in crate::storage::stores::ALL {
            let verdicts = reviewed.iter().find(|(name, _)| name == store).unwrap().1;
            let actions = crate::daemon::stores::actions(*store);
            assert_eq!(actions.len(), verdicts.len(), "{} grew without a destructive verdict", store.key());
            for action in actions {
                let destructive = verdicts.iter().find(|(name, _)| name == action).unwrap_or_else(|| panic!("{}.{action} has no destructive verdict", store.key())).1;
                if destructive { assert_eq!(super::a_store_action_needs(store.key(), action), super::Level::Admin, "{}.{action}", store.key()); }
            }
        }
    }

    use super::*;

    fn waiting(kind: &str) -> super::super::perm::Pending {
        super::super::perm::Pending { needs_user_password: false,
            session_id: "s_l".into(),
            call_id: "c1".into(),
            tool: "Bash".into(),
            summary: "x".into(),
            whole: "x".into(),
            classification: "write".into(),
            sandbox: String::new(),
            grant_scope: String::new(),
            folder_scope: String::new(),
            facts: Vec::new(),
            details: Vec::new(),
            kind: kind.into(),
            heading: String::new(),
            confirm: false,
            answer: None,
            operator: None,
            reach: None,
        }
    }

    #[test]
    fn every_configuration_dispatch_requires_admin() {
        let source = include_str!("../cli/slash.rs");
        let dispatch = source.split_once("match command {").unwrap().1.split_once("\nfn nearest_slash").unwrap().0;
        let mut commands = std::collections::BTreeSet::new();
        for line in dispatch.lines() {
            if let Some(arm) = line.strip_prefix("        ") && arm.starts_with('"') && let Some((names, _)) = arm.split_once("=>") {
                commands.extend(names.split('"').skip(1).step_by(2).filter(|name| !name.is_empty()).map(str::to_string));
            }
        }
        for word in crate::cli::slash::HELP.split_whitespace().filter(|word| word.starts_with('/')) {
            commands.insert(word.trim_start_matches('/').to_string());
        }
        assert!(commands.len() >= 30, "the dispatch walk did not find the slash aliases");
        for command in commands {
            let text = format!("/{command} on skill_loaded");
            let mut menu = crate::cli::ui::statusbar::Menu::new(Vec::new(), Vec::new(), Vec::new());
            let effect = crate::cli::slash::run(&text, &mut menu, &[], &[]);
            if matches!(effect, crate::cli::slash::Effect::Configure(_) | crate::cli::slash::Effect::McpAuth(_) | crate::cli::slash::Effect::Rebel(_) | crate::cli::slash::Effect::Hooks(crate::cli::slash::HooksCommand::On(_) | crate::cli::slash::HooksCommand::Off(_))) {
                assert_eq!(typed_line_needs(&text, &menu, &[]), Level::Admin, "{text} dispatches a privileged effect");
            }
        }
    }

    #[test]
    fn typed_commands_match_the_levels_of_their_effects() {
        let home = crate::storage::scratch::root().join(format!("typed-levels-{}", crate::session::live::new_id()));
        for (name, flag) in [("loose", "trust_read_verdicts"), ("strict", "force_prompt_unmatched"), (crate::session::chosen::REBEL_MODE, "trust_read_verdicts")] {
            let dir = home.join("modes").join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(crate::modes::package::MANIFEST_FILE), format!("[mode]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"Test policy\"\nlicense = \"AGPL-3.0\"\n[layers]\nfull = \"full.md\"\n[policy]\nenforce_gates = []\n[classifier]\n{flag} = true\n")).unwrap();
            std::fs::write(dir.join("full.md"), "Test layer").unwrap();
        }
        let mut menu = crate::cli::ui::statusbar::Menu::new(Vec::new(), Vec::new(), Vec::new());
        menu.active_modes = vec!["strict".to_string()];
        let modes = crate::context::load::modes(&crate::storage::Layout::at(&home));
        for command in ["/hooks on skill_loaded", "/hooks off skill_loaded", "/mcp-auth server", "/mcp_auth server", "/rebel", "/model-config", "/model_config", "/modelconfig", "/web-config", "/web_config", "/webconfig", "/search-config", "/rebel-config", "/rebel_config", "/rebelconfig", "/plugin-config", "/plugin_config", "/pluginconfig", "/plugins", "  ///mode LOO", "/mode loose", "/mode off strict", "/mode none"] {
            assert_eq!(typed_line_needs(command, &menu, &modes), Level::Admin, "{command}");
        }
        for command in ["/rebel status", "/rebel off", "/hooks", "/hooks list", "/hooks reload", "ordinary task", "/help", "/mode", "/mode off", "/mode off loose", "/clear", "/plan approve", "/end"] {
            assert_eq!(typed_line_needs(command, &menu, &modes), Level::Write, "{command}");
        }
        menu.active_modes.clear();
        assert_eq!(typed_line_needs("/mode none", &menu, &modes), Level::Write);
        assert!(!modes.iter().any(|mode| mode.name == crate::session::chosen::REBEL_MODE), "a mode package named for Rebel Mode was loaded");
        assert_eq!(typed_line_needs(&format!("/mode {}", crate::session::chosen::REBEL_MODE), &menu, &modes), Level::Write, "no package of Rebel Mode's name can load, so `/mode rebel` only says there is no such mode");
        std::fs::remove_dir_all(home).unwrap();
    }

    fn a_start(agent: Option<&str>, mode: Option<&str>, resume: Option<&str>) -> ClientMessage {
        ClientMessage::SessionStart {
            project_path: ".".into(),
            model: String::new(),
            detach: true,
            task: None,
            asked: crate::daemon::protocol::Asked { agent: agent.map(str::to_string), mode: mode.map(str::to_string), ..Default::default() },
            resume: resume.map(str::to_string),
        }
    }

    #[test]
    fn a_start_as_an_agent_whose_own_mode_needs_admin_needs_admin() {
        let home = crate::storage::scratch::root().join(format!("agent-mode-levels-{}", crate::session::live::new_id()));
        for (name, flag) in [("loose", "trust_read_verdicts = true"), ("steady", "force_prompt_unmatched = false")] {
            let dir = home.join("modes").join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(crate::modes::package::MANIFEST_FILE), format!("[mode]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"Test policy\"\nlicense = \"AGPL-3.0\"\n[layers]\nfull = \"full.md\"\n[policy]\nenforce_gates = []\n[classifier]\n{flag}\n")).unwrap();
            std::fs::write(dir.join("full.md"), "Test layer").unwrap();
        }
        for (agent, mode) in [("loosed", "loose"), ("steadied", "steady"), ("rebellious", crate::session::chosen::REBEL_MODE), ("unmoded", "")] {
            let dir = home.join("agents").join(agent);
            std::fs::create_dir_all(&dir).unwrap();
            let declared = if mode.is_empty() { String::new() } else { format!("mode = \"{mode}\"\n") };
            std::fs::write(dir.join(crate::agents::identity::MANIFEST_FILE), format!("[agent]\nname = \"{agent}\"\nversion = \"1.0.0\"\nsummary = \"Test agent\"\nlicense = \"AGPL-3.0\"\n\n[identity]\nrole = \"tester\"\npersona = \"Checks one thing.\"\n\n[runtime]\n{declared}\n[memory]\nscope = \"agent\"\n\n[schedule]\ntype = \"event-driven\"\n")).unwrap();
        }
        let layout = crate::storage::Layout::at(&home);
        let known: Vec<(String, Option<String>)> = crate::agents::builtin::known(&layout).into_iter().map(|agent| (agent.name.clone(), agent.runtime.declared_mode().map(str::to_string))).collect();
        for (agent, mode) in [("loosed", Some("loose")), ("steadied", Some("steady")), ("unmoded", None)] {
            assert!(known.iter().any(|(name, declared)| name == agent && declared.as_deref() == mode), "the fixture agent {agent} did not load with its mode: {known:?}");
        }
        for (id, agent) in [("s_loosed", "loosed"), ("s_steadied", "steadied")] {
            let at = layout.session_events(id);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(&at, format!("{}\n", serde_json::json!({"payload": {"agent": agent, "model_id": "test/model", "project_path": ".", "pid": 1}, "seq": 0, "session": id, "ts": crate::events::clock::now_iso8601(), "type": "session_start"}))).unwrap();
        }
        let broker = super::super::perm::Broker::new();
        let needs = |message: &ClientMessage| level_in_context(message, &home, &broker);
        let admin = [
            ("a new start as an agent whose own mode loosens the classifier", a_start(Some("loosed"), None, None)),
            ("a new start as an agent whose own mode is rebel", a_start(Some("rebellious"), None, None)),
            ("a resume of a session that ran as an agent whose own mode loosens the classifier", a_start(None, None, Some("s_loosed"))),
            ("a start naming a loosening mode over an agent whose own mode does not", a_start(Some("steadied"), Some("loose"), None)),
        ];
        let write = [
            ("a new start as an agent whose own mode does not loosen anything", a_start(Some("steadied"), None, None)),
            ("a new start as an agent with no mode", a_start(Some("unmoded"), None, None)),
            ("a new start as the built-in agent", a_start(Some("minuteman"), None, None)),
            ("a resume of a session that ran as an agent whose own mode does not loosen anything", a_start(None, None, Some("s_steadied"))),
            ("a start naming a plain mode over an agent whose own mode loosens the classifier", a_start(Some("loosed"), Some("steady"), None)),
            ("a plain start", a_start(None, None, None)),
        ];
        let admin: Vec<(&str, Level)> = admin.iter().map(|(what, message)| (*what, needs(message))).collect();
        let write: Vec<(&str, Level)> = write.iter().map(|(what, message)| (*what, needs(message))).collect();
        std::fs::remove_dir_all(&home).unwrap();
        for (what, needed) in admin { assert_eq!(needed, Level::Admin, "{what}"); }
        for (what, needed) in write { assert_eq!(needed, Level::Write, "{what}"); }
    }

    #[test]
    fn allowing_once_a_call_that_widens_the_sandbox_is_admin() {
        let home = crate::storage::scratch::root().join(format!("levels-{}", std::process::id()));
        let once = ClientMessage::PermDecide { session_id: "s_l".into(), call_id: "c1".into(), answer: Answer::Once, typed: None, reason: None };
        for (kind, needed) in [(crate::cli::ui::permission::WAIVER_KIND, Level::Admin), (CATASTROPHIC_KIND, Level::Admin), (crate::security::host_key_trust::KIND, Level::Admin), ("single", Level::Write)] {
            let broker = super::super::perm::Broker::new();
            let asking = broker.clone();
            let pending = waiting(kind);
            let held = std::thread::spawn(move || asking.request(pending));
            assert!(broker.wait_until_pending("s_l", std::time::Duration::from_secs(5)));
            let asked = broker.outstanding("s_l")[0].call_id.clone();
            let once = match once.clone() { ClientMessage::PermDecide { session_id, answer, typed, reason, .. } => ClientMessage::PermDecide { session_id, call_id: asked, answer, typed, reason }, other => other };
            assert_eq!(level_in_context(&once, &home, &broker), needed, "{kind}");
            broker.cancel("s_l", "done");
            let _ = held.join();
        }
    }

    #[test]
    fn a_pending_calendar_delete_needs_admin_but_a_denial_does_not() {
        let broker = super::super::perm::Broker::new();
        let asking = broker.clone();
        let mut pending = waiting(SCHEDULE_DELETE_KIND);
        pending.tool = "Schedule".into();
        let held = std::thread::spawn(move || asking.request(pending));
        assert!(broker.wait_until_pending("s_l", std::time::Duration::from_secs(5)));
        let asked = broker.outstanding("s_l")[0].call_id.clone();
        let mut message = ClientMessage::PermDecide { session_id: "s_l".into(), call_id: asked, answer: Answer::Once, typed: None, reason: None };
        let needed = level_in_context(&message, std::path::Path::new("."), &broker);
        if let ClientMessage::PermDecide { answer, .. } = &mut message { *answer = Answer::Deny; }
        let denial = level_in_context(&message, std::path::Path::new("."), &broker);
        broker.cancel("s_l", "done");
        held.join().unwrap();
        assert_eq!(needed, Level::Admin, "a Write device approved a calendar deletion");
        assert_eq!(denial, Level::Read);
    }

    #[test]
    fn stopping_a_turn_and_taking_control_need_write_as_typing_does() {
        let session_id = "s_levels".to_string();
        for message in [ClientMessage::TurnStop { session_id: session_id.clone() }, ClientMessage::ControlTake { session_id: session_id.clone() }] {
            assert_eq!(level_needed(&message), level_needed(&ClientMessage::Input { input_id: None, session_id: session_id.clone(), text: String::new() }), "{message:?}");
            assert_eq!(level_needed(&message), Level::Write, "{message:?}");
        }
    }

    #[test]
    fn a_setting_is_admin_unless_it_is_named_as_work() {
        assert_eq!(a_setting_needs("display.theme"), Level::Write);
        assert_eq!(a_setting_needs("model_timeout_sec"), Level::Write);
        for yours in ["sandbox", "dashboard.bind", "network.egress_allowlist", "displayed", "model.api_key", "rebel.enabled", "schedule.reminder_delivery", "schedule.reminder_destination"] {
            assert_eq!(a_setting_needs(yours), Level::Admin, "{yours}");
        }
    }

    #[test]
    fn a_standing_grant_and_rebel_are_admin_and_one_call_is_work() {
        let decide = |answer| ClientMessage::PermDecide {
            session_id: "s".into(),
            call_id: "c".into(),
            answer,
            typed: None,
            reason: None,
        };
        assert_eq!(level_needed(&decide(Answer::Once)), Level::Write);
        assert_eq!(level_needed(&decide(Answer::Session)), Level::Admin);
        assert_eq!(level_needed(&decide(Answer::Folder)), Level::Admin);
        assert_eq!(level_needed(&decide(Answer::Always)), Level::Admin);
        let rebel = ClientMessage::ModeSet { session_id: "s".into(), mode: crate::session::chosen::REBEL_MODE.into(), activate: true };
        assert_eq!(level_needed(&rebel), Level::Admin);
        assert_eq!(a_store_action_needs("notes", "list"), Level::Read);
        assert_eq!(a_store_action_needs("notes", "save"), Level::Write);
        assert_eq!(a_store_action_needs(AUTOMATIONS, "create"), Level::Admin);
        let deploy = |platform: &str| ClientMessage::Deploy { session_id: "s".into(), platform: platform.into(), destination: String::new() };
        assert_eq!(level_needed(&deploy("device:abc")), Level::Write, "handing a session to a device is work");
        assert_eq!(level_needed(&deploy("telegram")), Level::Admin, "a copy sent off the machine is not");
    }
}
