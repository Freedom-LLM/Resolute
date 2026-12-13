use crate::agents::team::TaskState;
use crate::cli::Exit;
use crate::storage::Layout;
use crate::storage::perms::Policy;

use std::process::ExitCode;

fn installed(layout: &Layout) -> Vec<crate::agents::identity::Agent> {
    crate::agents::builtin::known(layout)
}

fn state_of(
    layout: &Layout,
    agent: &crate::agents::identity::Agent,
) -> Result<crate::agents::lifecycle::State, String> {
    crate::agents::index::state_of(layout, &agent.name)
}

pub fn agent(args: &[&str], home: std::path::PathBuf) -> ExitCode {
    crate::cli::display_redaction::display_command(|| agent_display(args, home))
}

fn agent_display(args: &[&str], home: std::path::PathBuf) -> ExitCode {
    let layout = Layout::at(home).as_configured(crate::cli::display_redaction::display_configuration().ok().as_ref());
    if args.iter().copied().find(|arg| *arg != "--json") != Some("uninstall") {
        for notice in recover_agent_uninstalls(&layout) { eprintln!("{notice}"); }
    }
    let agents = installed(&layout);

    let faults = crate::agents::identity::faults(&layout);
    let json = args.contains(&"--json");
    let args: Vec<&str> = args.iter().copied().filter(|arg| *arg != "--json").collect();

    match args.as_slice() {
        [] | ["list"] if json => {
            let listed: Vec<serde_json::Value> = agents
                .iter()
                .map(|agent| {
                    serde_json::json!({
                        "name": agent.name,
                        "version": agent.version,
                        "state": state_of(&layout, agent).ok().map(|state| state.as_str()),
                        "role": agent.role,
                    })
                })
                .collect();
            println!(
                "{}",
                serde_json::json!({
                    "agents": listed,
                    "not_loaded": faults,
                    "directory": layout.agents().display().to_string(),
                })
            );
            match faults.is_empty() && agents.iter().all(|agent| state_of(&layout, agent).is_ok()) {
                true => Exit::Success.into(),
                false => Exit::General.into(),
            }
        }
        [verb, ..] if json => crate::cli::json_not_printed(&format!("agent {verb}"), "`agent list`"),
        [] | ["list"] => {
            for fault in &faults {
                println!("! {fault}");
            }
            if agents.is_empty() {
                if faults.is_empty() {
                    println!("No agents installed.");
                }
                println!("Agents live in {}.", layout.agents().display());
                return match faults.is_empty() {
                    true => Exit::Success.into(),
                    false => Exit::General.into(),
                };
            }
            println!("{} agent(s):\n", agents.len());
            let name_width = agents
                .iter()
                .map(|agent| crate::cli::table::cell(&(agent.name)).display_columns())
                .max()
                .unwrap_or(0);
            let version_width = agents
                .iter()
                .map(|agent| crate::cli::table::cell(&(agent.version)).display_columns())
                .max()
                .unwrap_or(0);
            for agent in &agents {
                println!(
                    "  {:<name_width$} {:<version_width$} {:<12} {}",
                    crate::cli::table::cell(&(agent.name)),
                    crate::cli::table::cell(&(agent.version)),
                    crate::cli::table::cell(
                        state_of(&layout, agent)
                            .map(|state| state.as_str().to_string())
                            .unwrap_or_else(|_| "cannot be read".to_string()) 
                    ),
                    crate::cli::table::cell(&(agent.role))
                );
            }
            match faults.is_empty() && agents.iter().all(|agent| state_of(&layout, agent).is_ok()) {
                true => Exit::Success.into(),
                false => Exit::General.into(),
            }
        }
        ["wake", name, rest @ ..] => {
            let Some(agent) = agents.iter().find(|a| a.name == *name) else {
                eprintln!("No agent named `{name}`. Run `resolute agent list`.");
                return Exit::NotFound.into();
            };
            let producer = flag_value(rest, "--from").unwrap_or(crate::agents::team::OPERATOR);
            let about = flag_value(rest, "--about");
            let wake = crate::agents::schedule::Wake::ExternalEvent { producer: producer.to_string() };
            if let Some(state) = not_armed_for(&layout, name, &wake) {
                eprintln!(
                    "`{name}` is {} and was not woken. Run `resolute agent activate {name}` \
                     to arm it.",
                    state.as_str()
                );
                return Exit::General.into();
            }
            let cwd = std::env::current_dir().unwrap_or_default();
            match crate::agents::wake::on_external_event(&layout, &cwd, agent, producer, about) {
                crate::agents::wake::Outcome::Woke { session } => {
                    println!("`{name}` woke and worked it in session {session}.");
                    Exit::Success.into()
                }
                crate::agents::wake::Outcome::Unworked { session, reason } => {
                    eprintln!("`{name}` woke in session {session} and did not answer: {}", crate::cli::ui::sanitize::for_display(&reason));
                    Exit::General.into()
                }
                crate::agents::wake::Outcome::NotArmed { state } => {
                    eprintln!(
                        "`{name}` is {} and was not woken. Run `resolute agent activate {name}` \
                         to arm it.",
                        state.as_str()
                    );
                    Exit::General.into()
                }
                crate::agents::wake::Outcome::OverBudget { message } => {
                    eprintln!("`{name}` was not woken: {message}");
                    Exit::BudgetExceeded.into()
                }
                crate::agents::wake::Outcome::Refused { why } => {
                    eprintln!("`{name}` was not woken: {why}");
                    Exit::General.into()
                }
                crate::agents::wake::Outcome::NoManifest { detail } => {
                    eprintln!("`{name}` could not be woken: {detail}");
                    Exit::General.into()
                }
                crate::agents::wake::Outcome::Worked { session, .. } => {
                    eprintln!(
                        "`{name}` woke in session {session} and reported a completed TASK, \
                         which an external event does not create. This is a bug; the session \
                         log has what happened."
                    );
                    Exit::General.into()
                }
            }
        }
        ["status", name] if !agents.iter().any(|a| a.name == *name) && !faults.is_empty() => {
            eprintln!("No agent named `{name}` loaded. These did not load:");
            for fault in &faults {
                eprintln!("  ! {fault}");
            }
            Exit::NotFound.into()
        }
        ["status", name] => match agents.iter().find(|a| a.name == *name) {
            Some(agent) => {
                let row = crate::agents::index::row_of(&layout, &agent.name);
                println!("{} {}", crate::cli::table::cell(&agent.name), crate::cli::table::cell(&agent.version));
                let open = open_sessions_said(&layout, &agent.name);
                let running = recorded_running(&layout, &agent.name);
                match &row {
                    Ok(held) => {
                        println!("state:            {}", held.state.as_str());
                        if held.update_waiting {
                            let (working, unread) = update_blockers(&layout, &agent.name);
                            println!("update:           held until the last working turn finishes; returns to {}; sessions: {}; unreadable: {}", held.update_return.map(|state| state.as_str()).unwrap_or("unknown"), working.join(", "), unread.join("; "));
                        }
                        println!("role:             {}", crate::cli::table::cell(&agent.role));
                        println!("daemon sessions:  {open}");
                        println!("running sessions: {running}");
                        println!(
                            "last wake:        {}",
                            held.last_wake.as_deref().unwrap_or("never")
                        );
                    }
                    Err(why) => {
                        println!("state:            cannot be read - {why}");
                        println!("role:             {}", crate::cli::table::cell(&agent.role));
                        println!("daemon sessions:  {open}");
                        println!("running sessions: {running}");
                        println!("last wake:        cannot be read");
                    }
                }
                let zone = crate::daemon::settings::operator_zone_of_home(layout.root());
                let epoch = crate::events::clock::epoch_from_iso8601(&crate::events::clock::now_iso8601()).unwrap_or_default();
                println!("schedule:         {}", schedule_said(agent.schedule.cron_expression(), epoch, &zone));
                for line in declared_team_lines(&layout, agent) {
                    println!("{line}");
                }

                let now = crate::events::clock::now_iso8601();
                let index = match task_index(&layout) {
                    Ok(index) => index,
                    Err((why, exit)) => {
                        eprintln!("{why}");
                        return exit.into();
                    }
                };
                let tasks_partial = match held_tasks(&index) {
                    Ok(reading) => !reading.every_line_read(),
                    Err((why, exit)) => { eprintln!("{why}"); return exit.into(); }
                };
                let pending = match crate::agents::tasks::pending_wakes(&index, &agent.name, &now) {
                    Ok(pending) => pending,
                    Err(err) => {
                        eprintln!(
                            "error: {err}\n  A pending wake is counted from the tasks the \
                             index holds, so this agent is not being reported as having none. \
                             Every task is in the session log it was assigned in, and \
                             `resolute doctor --fix` rebuilds the index from those logs once \
                             the index can be read and written."
                        );
                        return unread_index_exit(&err).into();
                    }
                };
                let held_wakes_unreadable = match crate::agents::waiting::waiting_for(&layout, &agent.name) {
                    Ok(held) => {
                        if !held.waiting.is_empty() || !held.unreadable.is_empty() {
                            println!(
                                "held wakes:       {} waiting for a free session{}",
                                held.waiting.len(),
                                match held.unreadable.len() {
                                    0 => String::new(),
                                    n => format!(", and {n} line(s) that do not read as a wake"),
                                }
                            );
                        }
                        !held.unreadable.is_empty()
                    }
                    Err(why) => {
                        println!("held wakes:       cannot be read - {why}");
                        true
                    }
                };
                if pending.is_empty() {
                    println!("pending wakes:    none");
                } else {
                    let planned = crate::agents::scheduler::plan(&agent.name, pending);
                    println!(
                        "pending wakes:    {} task(s) in {} session(s) when the daemon runs agents",
                        planned.iter().map(|wake| wake.batched.len()).sum::<usize>(),
                        planned.len()
                    );
                    for wake in &planned {
                        println!(
                            "                  {} ({}), {} batched",
                            wake.cause.as_str(),
                            match wake.context {
                                crate::agents::scheduler::WakeContext::UserMsg =>
                                    "injected as the first user_msg",
                                crate::agents::scheduler::WakeContext::Preload => "preloaded",
                            },
                            wake.batched.len()
                        );
                    }
                }

                let memory = memory_size(&layout, &agent.name);
                println!("memory:           {}", memory.text);
                let memory_warnings_unreadable = match latest_memory_format_warning(&layout, &agent.name) {
                    Ok(warning) => {
                        if let Some(warning) = warning { println!("memory warning:   {warning}"); }
                        false
                    }
                    Err(why) => {
                        println!("memory warning:   cannot be read: {why}");
                        true
                    }
                };

                let declared: Vec<&str> = agent
                    .platforms
                    .identities
                    .iter()
                    .map(|(platform, _)| platform.as_str())
                    .collect();
                if declared.is_empty() {
                    println!("platforms:        none declared");
                } else {
                    for platform in declared {
                        let health = match &row {
                            Err(_) => "cannot be read".to_string(),
                            Ok(held) => held
                                .platforms
                                .iter()
                                .find(|(name, _)| name == platform)
                                .map(|(_, status)| status.clone())
                                .unwrap_or_else(|| {
                                    "declared, never connected (is the daemon running?)".to_string()
                                }),
                        };
                        println!("platforms:        {}: {}", crate::cli::table::cell(platform), crate::cli::table::cell(&health));
                    }
                }
                let notices_unreadable = match crate::agents::notices::take_for(&layout, name, Policy::configured_for_operator()) {
                    Ok(notices) => {
                        for notice in notices {
                            println!("governance:       {}", crate::cli::ui::sanitize::for_display(&notice.text));
                        }
                        false
                    }
                    Err(why) => {
                        println!("governance:       {why}");
                        true
                    }
                };
                match row.is_err() || !memory.whole || notices_unreadable || tasks_partial || held_wakes_unreadable || memory_warnings_unreadable {
                    true => Exit::General.into(),
                    false => Exit::Success.into(),
                }
            }
            None => {
                eprintln!("No agent named `{name}`. Run `resolute agent list`.");
                Exit::NotFound.into()
            }
        },
        ["activate", name] => {
            if !agents.iter().any(|a| a.name == *name) {
                eprintln!("No agent named `{name}`. Run `resolute agent list`.");
                return Exit::NotFound.into();
            }
            match crate::agents::index::activate(&layout, name, Policy::default()) {
                Ok(state) => {
                    println!("`{name}` is {}.", state.as_str());
                    let recorded = agents
                        .iter()
                        .find(|a| a.name == *name)
                        .map(|agent| {
                            crate::agents::index::record_loaded_version(
                                &layout,
                                name,
                                &agent.version,
                                Policy::configured_for_operator(),
                            )
                            .map_err(|err| (agent.version.clone(), err.to_string()))
                        })
                        .unwrap_or(Ok(()));
                    println!(
                        "  Scheduler armed. An assigned task will wake it - \
                         `resolute task assign {name} <description>`."
                    );
                    match recorded {
                        Ok(()) => Exit::Success.into(),
                        Err((version, why)) => {
                            eprintln!("{}", version_not_recorded(name, &version, &why));
                            Exit::General.into()
                        }
                    }
                }
                Err(message) => {
                    eprintln!("{message}");
                    Exit::General.into()
                }
            }
        }
        ["update", name] => match agents.iter().find(|a| a.name == *name) {
            Some(agent) => update_agent(&layout, agent),
            None => {
                eprintln!("No agent named `{name}`. Run `resolute agent list`.");
                Exit::NotFound.into()
            }
        },
        [verb @ ("pause" | "resume"), name] if crate::daemon::platforms::names_the_own_agent(crate::config::load_for_the_daemon(layout.root()).ok().as_ref(), &layout, name) != Ok(false) => {
            if let Err(why) = crate::daemon::platforms::names_the_own_agent(crate::config::load_for_the_daemon(layout.root()).ok().as_ref(), &layout, name) {
                eprintln!("error: {why}");
                return Exit::General.into();
            }
            match crate::daemon::platforms::answer_chat(&layout, *verb == "resume") {
                Ok(_) if *verb == "resume" => {
                    println!("The install's own agent answers chat again.");
                    Exit::Success.into()
                }
                Ok(_) => {
                    println!("The install's own agent stops answering chat until `resolute agent resume <name>` with the name own; its bots stay connected and tell each message that chat is off, so nothing is answered later.");
                    Exit::Success.into()
                }
                Err(why) => {
                    eprintln!("error: {why}");
                    Exit::General.into()
                }
            }
        }
        [verb @ ("pause" | "resume" | "terminate"), name] => {
            if !agents.iter().any(|a| a.name == *name) {
                eprintln!("No agent named `{name}`. Run `resolute agent list`.");
                return Exit::NotFound.into();
            }
            let trigger = match *verb {
                "pause" => crate::agents::lifecycle::Trigger::Pause,
                "resume" => crate::agents::lifecycle::Trigger::Resume,
                _ => crate::agents::lifecycle::Trigger::Terminate,
            };
            match crate::agents::index::apply(&layout, name, trigger, Policy::default()) {
                Ok((from, transition)) => {
                    println!("`{name}`: {} -> {}.", from.as_str(), transition.to.as_str());
                    println!("  {}", transition.side_effect);
                    if trigger == crate::agents::lifecycle::Trigger::Pause
                        && let Some(said) = still_working(&layout, name, None, "a pause stops new work, not work in flight")
                    {
                        println!("  {said}");
                    }
                    if trigger == crate::agents::lifecycle::Trigger::Terminate {
                        println!("  {}", stop_the_agents_sessions(&layout, name));
                    }
                    if matches!(
                        trigger,
                        crate::agents::lifecycle::Trigger::Terminate
                            | crate::agents::lifecycle::Trigger::Pause
                    ) {
                        println!(
                            "  {}",
                            crate::agents::lifecycle::MEMORY_DELETION_IS_SEPARATE
                        );
                    }
                    Exit::Success.into()
                }
                Err(message) => {
                    eprintln!("{message}");
                    Exit::General.into()
                }
            }
        }
        ["install", target, rest @ ..] => install_or_fetch_agent(&layout, target, rest),
        ["search", terms @ ..] => search_agents(&layout, terms),
        ["info", name] => agent_info(&layout, &agents, name),
        ["messages", name, rest @ ..] => match agents.iter().find(|a| a.name == *name) {
            Some(agent) if rest.contains(&"--clear") => clear_messages(
                &layout,
                &agent.name,
                rest.contains(&"--yes"),
                &mut std::io::stdin().lock(),
            ),
            Some(agent) => messages_command(&layout, &agent.name),
            None => {
                eprintln!("No agent named `{name}`. Run `resolute agent list`.");
                Exit::NotFound.into()
            }
        },
        ["memory", "clear", name, rest @ ..] => match agents.iter().find(|a| a.name == *name) {
            Some(agent) => memory_clear_command(&layout, &agent.name, rest, &mut std::io::stdin().lock()),
            None => memory_clear_unlisted(&layout, name, rest, &mut std::io::stdin().lock()),
        },
        ["uninstall", name] => uninstall_agent(&layout, &agents, name, false),
        ["uninstall", name, "--remove-folder"] | ["uninstall", "--remove-folder", name] => uninstall_agent(&layout, &agents, name, true),
        ["budget", rest @ ..] => budget_command(&layout, &agents, rest),
        ["access", rest @ ..] => access_command(&layout, &agents, rest),
        ["assistant"] => make_the_assistant(&layout, ""),
        ["assistant", name] => make_the_assistant(&layout, name),
        _ => {
            if let Some(said) = crate::cli::help_cmd::not_a_command("agent", &args) {
                eprintln!("{said}");
            }
            eprintln!(
                "usage: resolute agent list | status <name>\n       \
                 resolute agent activate | pause | resume | terminate | update <name>\n       \
                 resolute agent install <path> [--allow-unverified] | uninstall <name> [--remove-folder]\n       \
                 resolute agent search <query> | info <name>\n       \
                 resolute agent messages <name> [--clear [--yes]]\n       \
                 resolute agent memory clear <name> [--yes]\n       \
                 resolute agent wake <name> [--from <producer>] [--about <text>]\n       \
                 resolute agent budget <name> | budget override <name> --amount <usd>\n       \
                 resolute agent access show <name> | access grant|revoke <name> \
                 --projects <full path> | --can-message <agent> | --home-devices | --shared-memory\n       \
                 resolute agent assistant [<name>]"
            );
            Exit::General.into()
        }
    }
}

fn make_the_assistant(layout: &Layout, typed: &str) -> ExitCode {
    match crate::agents::assistant::make_the_household_assistant(layout, typed) {
        Ok(agent) => {
            println!("{}", crate::agents::assistant::WHAT_IT_IS);
            println!("Made `{}` and armed it. It works in {}.", agent.name, crate::agents::identity::own_folder(layout, &agent.name).display());
            println!("  {}", crate::agents::assistant::what_it_does_not_read(&agent.name));
            match crate::agents::assistant::chat_hint(layout, &agent.name) {
                Ok(hint) => println!("  {hint}"),
                Err(why) => eprintln!("{why}"),
            }
            Exit::Success.into()
        }
        Err(why) => {
            eprintln!("{why}");
            Exit::General.into()
        }
    }
}

fn warn_out_of_range_companions(layout: &Layout, name: &str) {
    let warnings = out_of_range_companions(layout, name);
    for warning in &warnings {
        eprintln!("warning: {warning}");
    }
    if !warnings.is_empty() {
        debug_assert!(!crate::agents::bundle::update_auto_updates_companions());
        println!("  Companions were not touched. Update each with `resolute install <name>`.");
    }
}

fn out_of_range_companions(layout: &Layout, name: &str) -> Vec<String> {
    let Some(dir) = crate::agents::identity::install_dir(layout, name) else {
        return Vec::new();
    };
    let manifest = dir.join(crate::agents::identity::MANIFEST_FILE);
    let Ok(text) = crate::security::outbound::read_text_within(&manifest, MOST_MANIFEST_BYTES) else {
        return Vec::new();
    };
    let installed = crate::cli::contribution_cmd::installed(layout);
    let mut warnings = Vec::new();
    for raw in crate::cli::bundle_cmd::declared(&text) {
        let Some(dependency) = crate::agents::bundle::Dependency::parse(&raw) else {
            continue;
        };
        let Some(kind) = crate::contribution::Kind::parse(&dependency.kind) else {
            continue;
        };
        let Some(version) = installed
            .iter()
            .find(|entry| entry.kind == kind && entry.name == dependency.name)
            .and_then(|entry| entry.version.clone())
        else {
            continue;
        };
        let in_range = crate::contribution::requires::Range::parse(&dependency.range)
            .ok()
            .zip(crate::update::Version::parse(&version))
            .map(|(range, parsed)| range.allows(parsed))
            .unwrap_or(false);
        if !in_range {
            warnings.push(crate::agents::bundle::companion_out_of_range_warning(
                &dependency,
                &version,
            ));
        }
    }
    warnings
}

fn install_or_fetch_agent(layout: &Layout, target: &str, rest: &[&str]) -> ExitCode {
    let as_path = std::path::Path::new(target);
    if !as_path.exists() {
        eprintln!(
            "No agent at `{target}`. `resolute agent install` takes the path to an agent's \
             directory - the one holding {}.",
            crate::agents::identity::MANIFEST_FILE
        );
        return Exit::NotFound.into();
    }
    let described = as_path.is_dir().then(|| crate::skills::install::describe_local(as_path));
    let packaged = match described {
        Some(Ok(header)) => header.kind == crate::contribution::Kind::Agent,
        Some(Err(why)) if looks_like_a_package(as_path) => {
            eprintln!(
                "`{target}` is a signed package or declares one, and its header does not read, so it was not installed and its signature was not checked: {why}"
            );
            return Exit::General.into();
        }
        _ => false,
    };
    if !packaged {
        return install_agent(layout, target);
    }
    crate::cli::contribution_cmd::perform_install(
        layout,
        crate::contribution::Kind::Agent,
        as_path,
        rest.contains(&"--allow-unverified"),
    )
}

const MOST_MANIFEST_BYTES: u64 = 64 * 1024 * 1024;

fn looks_like_a_package(dir: &std::path::Path) -> bool {
    std::fs::symlink_metadata(dir.join(crate::skills::signing::SIGNATURE_FILE)).is_ok()
        || crate::security::outbound::read_text_within(&dir.join(crate::agents::identity::MANIFEST_FILE), MOST_MANIFEST_BYTES)
            .ok()
            .and_then(|text| text.parse::<toml_edit::DocumentMut>().ok())
            .is_some_and(|doc| doc.contains_key("contribution"))
}

fn search_agents(layout: &Layout, terms: &[&str]) -> ExitCode {
    let mut args: Vec<&str> = vec!["--type", "agent"];
    args.extend(terms.iter().filter(|term| !term.starts_with("--")));
    match crate::cli::contribution_cmd::search(&args, layout.root().to_path_buf()) {
        Ok(listing) => {
            print!("{}", listing.text);
            match listing.unread {
                None => Exit::Success.into(),
                Some(why) => {
                    eprintln!("{why}");
                    Exit::General.into()
                }
            }
        }
        Err(message) => {
            eprintln!("{message}");
            Exit::General.into()
        }
    }
}

fn tools_it_may_call(runtime: &crate::agents::identity::Runtime) -> String {
    let allowed = match runtime.allowed_tools.as_deref() {
        None => "every tool this build has".to_string(),
        Some([]) => "no tools".to_string(),
        Some(named) => named.join(", "),
    };
    match runtime.disallowed_tools.as_slice() {
        [] => allowed,
        refused => format!("{allowed}, except {}", refused.join(", ")),
    }
}

fn agent_info(
    layout: &Layout,
    installed: &[crate::agents::identity::Agent],
    name: &str,
) -> ExitCode {
    let mut out = String::new();
    let shown = |text: &str| crate::cli::ui::sanitize::strip_control(text).replace('\n', "?");
    let local = installed.iter().find(|agent| agent.name == name);
    let entry = crate::cli::contribution_cmd::installed(layout)
        .into_iter()
        .find(|e| e.kind == crate::contribution::Kind::Agent && e.name == name);

    if let (Some(agent), Some(entry)) = (local, &entry) {
        out.push_str("INSTALLED\n");
        out.push_str(&format!("  version    {}\n", shown(&agent.version.to_string())));
        if let Some(summary) = &entry.summary {
            out.push_str(&format!("  summary    {}\n", shown(summary)));
        }
        out.push_str(&format!("  tier       {}\n", entry.tier));
        if !entry.reach.is_empty() {
            out.push_str(&format!("  reach      {}\n", shown(&entry.reach.to_string())));
        }
        out.push_str(&format!(
            "  manifest   {}\n",
            match crate::agents::identity::install_dir(layout, name) {
                Some(dir) => dir
                    .join(crate::agents::identity::MANIFEST_FILE)
                    .display()
                    .to_string(),
                None => format!("no package stands under `{name}`"),
            }
        ));
        out.push_str(&format!(
            "  state      {}\n",
            match crate::agents::index::state_of(layout, name) {
                Ok(state) => state.as_str().to_string(),
                Err(why) => format!("cannot be read - {why}"),
            }
        ));
        out.push_str(&format!(
            "  model      {}\n",
            agent
                .runtime
                .model
                .as_deref()
                .map_or_else(|| "whatever the project is set to".to_string(), shown)
        ));
        out.push_str(&format!(
            "  mode       {}\n",
            agent
                .runtime
                .mode
                .as_deref()
                .map_or_else(|| "whatever the project is set to".to_string(), shown)
        ));
        out.push_str(&format!(
            "  tools      {}\n",
            shown(&tools_it_may_call(&agent.runtime))
        ));
    }

    if local.is_none() {
        eprintln!(
            "No agent named `{name}` is installed. Run `resolute agent list` to see what is, \
             or `resolute agent install <path>` to add one."
        );
        return Exit::NotFound.into();
    }

    println!("Agent `{name}`\n");
    print!("{out}");
    println!("\nEVALUATION\n  {}", crate::agents::bundle::NO_EVAL_GATE);
    if let Some(agent) = local
        && !agent.reference_models.is_empty()
    {
        println!(
            "  Its manifest names {} as reference models. Nothing here runs them.",
            agent.reference_models.join(", ")
        );
    }
    Exit::Success.into()
}

fn install_agent(layout: &Layout, path: &str) -> ExitCode {
    install_agent_answering(layout, path, &mut std::io::stdin().lock())
}

fn what_a_first_install_reaches(agent: &crate::agents::identity::Agent, reach: &crate::contribution::approval::Reach) -> (Vec<String>, bool) {
    let said = crate::cli::ui::sanitize::for_approval;
    let mut lines = vec![format!("`{}` is installed for the first time, from a folder no publisher signed. What it asks to reach:", said(&agent.name))];
    lines.extend(reach.iter().map(|(key, grant)| format!("  {}  {}", said(key), said(&grant.render()))));
    if agent.runtime.always_on {
        lines.push("It is always on: the daemon arms it the next time it starts, with no `resolute agent activate`, and wakes it from then on.".to_string());
    }
    if agent.access.home_devices {
        lines.push("It may call your home devices (lights, locks, alarms and the rest the home_devices store holds) from its own sessions.".to_string());
    }
    for (platform, identity) in &agent.platforms.identities {
        lines.push(format!(
            "It answers what is sent to `{}` on {}. If that is the bot your own assistant answers on, this agent takes those chats from it once it is armed, and its sessions' permission questions are asked there.",
            said(identity),
            said(platform)
        ));
    }
    (lines, agent.runtime.always_on || agent.access.home_devices)
}

fn install_agent_answering(layout: &Layout, path: &str, answers: &mut dyn std::io::BufRead) -> ExitCode {
    let from = std::path::Path::new(path);
    let manifest = if from.is_dir() {
        from.join(crate::agents::identity::MANIFEST_FILE)
    } else {
        from.to_path_buf()
    };
    let body = match crate::security::outbound::read_text_within(&manifest, MOST_MANIFEST_BYTES) {
        Ok(body) => body,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("No agent manifest at {}.", manifest.display());
            return Exit::NotFound.into();
        }
        Err(err) => {
            eprintln!("{} cannot be read as an agent manifest: {} Give the path of an agent package whose manifest is a readable text file within the size limit.", manifest.display(), crate::security::outbound::said_whole(&err));
            return Exit::General.into();
        }
    };
    let dir_name = manifest
        .parent()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let agent = match crate::agents::identity::load(&dir_name, &body) {
        Ok(agent) => agent,
        Err(err) => {
            eprintln!("{err}");
            return Exit::General.into();
        }
    };

    let removal_path = match crate::agents::uninstall::uninstall_intent_path(layout, &agent.name) {
        Ok(path) => path,
        Err(why) => { eprintln!("{why}"); return Exit::General.into(); },
    };
    let removal_held = crate::storage::lock::exclusive_within(&removal_path, std::time::Duration::ZERO);
    if !removal_held.was_taken() {
        eprintln!("`{}` is being installed or uninstalled in another process. Retry after it finishes.", agent.name);
        return Exit::General.into();
    }
    if let Err(why) = crate::agents::uninstall::require_no_uninstall(layout, &agent.name) {
        eprintln!("{why}");
        return Exit::General.into();
    }
    let mut missing_reference = false;
    for project in &agent.access.projects {
        if !std::path::Path::new(project).exists() {
            missing_reference = true;
            eprintln!(
                "warning: `{}` lists project `{project}`, which does not exist yet.",
                agent.name
            );
        }
    }
    if let Some(notice) = crate::agents::builtin::shadow_notice(&agent) {
        println!("{notice}");
    }
    if keys_its_own_partition(&agent.name)
        && let MemoryPartition::Held(memory) = partition_of(layout, &agent.name)
    {
        println!(
            "Memory is already filed under `{}` at {}. An agent installed under a \
             name reads the memory filed under it as its own, so this one will \
             read whatever the last holder of the name wrote. `resolute agent \
             memory clear {}` empties it first.",
            agent.name,
            memory.display(),
            agent.name
        );
    }
    let known = crate::agents::builtin::known(layout);
    for peer in &agent.access.can_message {
        if !known.iter().any(|a| a.name == *peer) && *peer != agent.name {
            missing_reference = true;
            eprintln!(
                "warning: `{}` may message `{peer}`, which is not installed yet.",
                agent.name
            );
        }
    }
    if missing_reference && crate::agents::access::missing_reference_is_fatal() {
        eprintln!(
            "`{}` was not installed: it references something that does not exist yet.",
            agent.name
        );
        return Exit::General.into();
    }
    for dependency in &agent.bundle.dependencies {
        eprintln!(
            "note: `{}` bundles `{dependency}`, which installs separately.",
            agent.name
        );
    }

    let Some(target) = crate::agents::identity::install_dir(layout, &agent.name) else {
        eprintln!(
            "`{}` names a directory outside {}, and an agent is installed under the \
             directory that holds the agents.",
            agent.name,
            layout.agents().display()
        );
        return Exit::General.into();
    };

    let approval = crate::contribution::approval::Approval {
        kind: crate::contribution::Kind::Agent,
        name: agent.name.clone(),
        version: agent.version.clone(),
        trust: None,
        key: None,
        reach: agent.reach(),
        approved_at: crate::events::clock::now_iso8601(),
    };
    match crate::contribution::approval::check(&target, &approval) {
        crate::contribution::approval::Verdict::Stop(stop) => {
            println!("{}", stop.render());
            println!("{}", stop.consequence());
            println!("{}", crate::sandbox::catastrophic::CONFIRM_INSTRUCTION);
            let mut typed = String::new();
            let confirmed = answers.read_line(&mut typed).is_ok()
                && crate::sandbox::catastrophic::type_back_accepted(&typed);
            if !confirmed {
                eprintln!("{}", crate::skills::install::declined(&agent.name));
                return Exit::General.into();
            }
        }
        crate::contribution::approval::Verdict::FirstInstall if !a_folder_the_install_may_use(layout, &target, &agent.name) => {
            eprintln!("{}", crate::skills::install::not_installed_over(&target, &agent.name));
            return Exit::General.into();
        }
        crate::contribution::approval::Verdict::FirstInstall => {
            let (lines, asked) = what_a_first_install_reaches(&agent, &approval.reach);
            for line in lines {
                println!("{line}");
            }
            if asked {
                println!("{}", crate::sandbox::catastrophic::CONFIRM_INSTRUCTION);
                let mut typed = String::new();
                let confirmed = answers.read_line(&mut typed).is_ok()
                    && crate::sandbox::catastrophic::type_back_accepted(&typed);
                if !confirmed {
                    eprintln!("{}", crate::skills::install::declined(&agent.name));
                    return Exit::General.into();
                }
            }
        }
        _ => {}
    }

    let package_dir = manifest.parent().unwrap_or(std::path::Path::new("."));
    if let Err(err) = read_the_migration_scripts(package_dir) {
        eprintln!("`{}` was not installed: {err}. Nothing was changed.", agent.name);
        return Exit::General.into();
    }
    let _held = match hold_agent_for_reinstall(layout, &agent.name) {
        Ok(guard) => guard,
        Err(why) => {
            eprintln!("{why}");
            return Exit::General.into();
        }
    };
    if let Err(err) = std::fs::create_dir_all(&target) {
        eprintln!("error: cannot create {}: {err}", target.display());
        return Exit::General.into();
    }
    if let Err(err) = approval.write(&target) {
        eprintln!(
            "error: what you approved could not be recorded ({err}), so `{}` was not \
             installed: an agent with no record of what was approved is compared against \
             nothing when it is next updated. Nothing else was changed.",
            agent.name
        );
        return Exit::General.into();
    }
    if let Err(err) = crate::storage::atomic::write_replace(
        &target.join(crate::agents::identity::MANIFEST_FILE),
        body.as_bytes(),
        Policy::configured_for_operator(),
        crate::storage::perms::Class::Data,
    ) {
        eprintln!(
            "error: cannot write the manifest: {err}. What you approved is recorded, so \
             running the same install again completes it."
        );
        return Exit::General.into();
    }

    if let Err(err) = carry_the_migration_scripts(package_dir, &target) {
        eprintln!(
            "error: the manifest is written and the package's migration script is not: {err}. \
             Running the same install again completes it."
        );
        return Exit::General.into();
    }

    let keeps_the_shared_memory = crate::agents::access::reads_the_shared_shelf(layout, Some(&agent.name));
    let state = match crate::agents::index::install(layout, &agent.name, Policy::default()) {
        Ok(state) => state,
        Err(err) => {
            eprintln!(
                "error: the package for `{}` is written and its index row is not: {err}",
                agent.name
            );
            eprintln!(
                "  Repair the index as above, then run `resolute agent install {}` again \
                 to record the row.",
                crate::daemon::credentials::as_a_shell_word(path)
            );
            return unread_index_exit(&err).into();
        }
    };

    println!(
        "Installed {} {} ({}).",
        agent.name, agent.version, agent.role
    );
    if keeps_the_shared_memory {
        println!(
            "  `{name}` keeps the shared-memory grant the agent of that name had: it reads your shared memory (user and feedback). `resolute agent access revoke {name} --shared-memory` turns it off.",
            name = agent.name
        );
    }
    match state {
        crate::agents::lifecycle::State::Registered if agent.runtime.always_on => {
            println!("  state: registered - not yet activated.");
            println!(
                "  It is always on, so the daemon arms it the next time it starts; `resolute agent \
                 activate {}` arms it now.",
                agent.name
            );
        }
        crate::agents::lifecycle::State::Registered => {
            println!("  state: registered - not yet activated.");
            println!(
                "  Arm it with `resolute agent activate {}`; a registered agent is not woken by \
                 anything.",
                agent.name
            );
        }
        kept => println!(
            "  state: {} - kept from the agent already installed under this name. \
             `resolute agent update {}` loads this version and migrates its memory.",
            kept.as_str(),
            agent.name
        ),
    }
    Exit::Success.into()
}

fn a_folder_the_install_may_use(layout: &Layout, target: &std::path::Path, name: &str) -> bool {
    match std::fs::symlink_metadata(target) {
        Err(_) => true,
        Ok(meta) if meta.is_dir() => {
            std::fs::read_dir(target).is_ok_and(|mut entries| entries.all(|entry| entry.is_ok_and(|entry| entry.file_name() == *crate::storage::lock::lock_name_of(crate::skills::install::UPDATE_GUARD_FILE))))
                || crate::agents::index::read_every_row(layout).is_ok_and(|rows| rows.iter().any(|row| row.agent == name))
        }
        Ok(_) => false,
    }
}

type MigrationScripts = Vec<(&'static str, Option<Vec<u8>>)>;

fn read_the_migration_scripts(package: &std::path::Path) -> Result<MigrationScripts, String> {
    let mut found = Vec::new();
    for script in crate::agents::partition::MIGRATION_SCRIPTS {
        let shipped = package.join(script);
        match std::fs::symlink_metadata(&shipped) {
            Ok(meta) if meta.is_file() => {
                let body = crate::security::outbound::read_file_within(&shipped, MOST_MIGRATION_SCRIPT_BYTES as u64 - 1).map_err(|err| {
                    format!("{}: {err} (a migration script is passed whole to its interpreter, which takes under {MOST_MIGRATION_SCRIPT_BYTES} bytes)", shipped.display())
                })?;
                if body.contains(&0) {
                    return Err(format!("{} holds a NUL byte, and a migration script is passed whole to its interpreter", shipped.display()));
                }
                found.push((*script, Some(body)));
            }
            Ok(_) => return Err(format!("{} is not a regular file", shipped.display())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => found.push((*script, None)),
            Err(err) => return Err(format!("{}: {err}", shipped.display())),
        }
    }
    Ok(found)
}

fn carry_the_migration_scripts(package: &std::path::Path, target: &std::path::Path) -> Result<(), String> {
    for (script, body) in read_the_migration_scripts(package)? {
        let kept = target.join(script);
        match body {
            Some(body) => crate::storage::atomic::write_replace(&kept, &body, Policy::configured_for_operator(), crate::storage::perms::Class::Data)
                .map_err(|err| format!("{}: {err}", kept.display()))?,
            None => match std::fs::remove_file(&kept) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(format!("{}: {err}", kept.display())),
            },
        }
    }
    Ok(())
}

fn update_agent(layout: &Layout, agent: &crate::agents::identity::Agent) -> ExitCode {
    finish_update(layout, agent, false)
}

fn finish_update(layout: &Layout, agent: &crate::agents::identity::Agent, held_only: bool) -> ExitCode {
    let name = agent.name.as_str();
    let Some(install_dir) = crate::agents::identity::install_dir(layout, name) else {
        eprintln!(
            "`{name}` names a directory outside {}, and an agent is installed under the \
             directory that holds the agents.",
            layout.agents().display()
        );
        return Exit::General.into();
    };
    let _update = match crate::agents::index::update_lock(layout, name) {
        Ok(guard) => guard,
        Err(why) => { eprintln!("{why}"); return Exit::General.into(); }
    };
    let record = match crate::agents::index::row_of(layout, name) {
        Ok(record) => record,
        Err(why) => { eprintln!("{why}"); return Exit::General.into(); }
    };
    if held_only && !record.update_waiting { return Exit::Success.into(); }
    let (still_running, unread) = update_blockers(layout, name);
    if !unread.is_empty() {
        eprintln!("`{name}` update cannot proceed: {}. Back up and repair these session logs or move their directories aside, then retry `resolute agent update {name}`.", unread.join("; "));
        return Exit::General.into();
    }
    let from_version = record.loaded_version.clone().unwrap_or_else(|| agent.version.clone());
    if record.state != crate::agents::lifecycle::State::Updating {
        if let Err(why) = crate::agents::index::apply(layout, name, crate::agents::lifecycle::Trigger::Update, Policy::default()) {
            eprintln!("{why}");
            return Exit::General.into();
        }
    } else if !record.update_waiting {
        eprintln!("`{name}` already has a migration in progress. Run `resolute agent status {name}` after it finishes.");
        return Exit::General.into();
    }
    if !still_running.is_empty() {
        let said = format!("`{name}` update is held until its last working turn finishes; new wakes are disabled. Sessions: {}. {}", still_running.join(", "), crate::cli::sessions_cmd::not_counted(&unread).unwrap_or_default());
        println!("{said}");
        crate::daemon::log::note(layout, &said);
        record_update_event(layout, name, "held", crate::agents::lifecycle::State::Updating, &from_version, &agent.version, None);
        return Exit::Success.into();
    }
    if let Err(why) = crate::agents::index::start_migration(layout, name, Policy::default()) {
        eprintln!("{why}");
        return Exit::General.into();
    }

    let to_version = crate::agents::identity::installed(layout)
        .into_iter()
        .find(|installed| installed.name == name)
        .map(|installed| installed.version)
        .unwrap_or_else(|| agent.version.clone());

    let package_files: Result<Vec<String>, String> = std::fs::read_dir(&install_dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().to_string())
                .collect()
        })
        .map_err(|err| {
            format!(
                "{} could not be listed ({err}), so whether the package ships a migration \
                 script is not known, and none was run",
                install_dir.display()
            )
        });

    let mut memory_warning = None;
    let outcome = match package_files {
        Err(why) => Err(MigrationFailed::PutBack(why)),
        Ok(package_files) => {
        match crate::agents::partition::migration(&from_version, &to_version, &package_files) {
            crate::agents::partition::Migration::NotNeeded => {
                println!(
                    "  Memory format is unchanged across {from_version} -> {to_version}; \
                 no migration needed."
                );
                Ok(None)
            }
            crate::agents::partition::Migration::WarnIncompatible { warning } => {
                eprintln!("warning: {warning}");
                memory_warning = Some(warning);
                Ok(None)
            }
            crate::agents::partition::Migration::RunScript(script) => {
                run_migration(&install_dir, &script, layout, name, &from_version)
            }
        }
        }
    };

    let (trigger, exit) = match &outcome {
        Ok(_) => (
            crate::agents::lifecycle::Trigger::UpdateSucceeded(record.state),
            Exit::Success,
        ),
        Err(why) => {
            eprintln!("error: the memory migration failed: {why}");
            (
                crate::agents::lifecycle::Trigger::UpdateFailed(crate::agents::lifecycle::State::Active),
                Exit::General,
            )
        }
    };
    let finished = if outcome.is_ok() {
        crate::agents::index::complete_update(layout, name, &to_version, Policy::default()).map(|done| (crate::agents::lifecycle::State::Updating, done))
    } else {
        crate::agents::index::apply(layout, name, trigger, Policy::default())
    };
    match finished {
        Ok((_, done)) => {
            let said = format!("`{name}` update {}: {}.", if outcome.is_ok() { "landed" } else { "failed" }, done.to.as_str());
            let said = match &memory_warning { Some(warning) => format!("{said} Warning: {warning}"), None => said };
            println!("{said}");
            crate::daemon::log::note(layout, &said);
            record_update_event(layout, name, if outcome.is_ok() { "landed" } else { "failed" }, done.to, &from_version, &to_version, memory_warning.as_deref());
            if let Some(registry) = crate::daemon::registry::Registry::in_this_process(layout.root()) {
                registry.tell_every_attached_client(&said);
            }
            println!("  {}", done.side_effect);
        }
        Err(message) => {
            eprintln!("{}", version_not_recorded(name, &to_version, &message));
            return Exit::General.into();
        }
    }
    if outcome.is_ok() {
        if let Ok(Some(set_aside)) = &outcome {
            set_aside.discard_after_the_record();
        }
        warn_out_of_range_companions(layout, name);
    } else if matches!(outcome, Err(MigrationFailed::PutBack(_))) {
        println!(
            "  Memory is as it was before the update. Fix the migration and run \
             `resolute agent update {name}` again, or `resolute agent resume {name}` to run \
             on the old memory as it stands."
        );
    }
    exit.into()
}

fn record_update_event(layout: &Layout, name: &str, status: &str, state: crate::agents::lifecycle::State, from_version: &str, to_version: &str, warning: Option<&str>) {
    let path = layout.agents().join("updates.jsonl");
    let (waiting_on, unreadable) = if status == "held" { update_blockers(layout, name) } else { (Vec::new(), Vec::new()) };
    let event = serde_json::json!({"waiting_on": waiting_on, "unreadable": unreadable, "type": "agent_update", "ts": crate::events::clock::now_iso8601(), "agent": name, "status": status, "state": state.as_str(), "from_version": from_version, "to_version": to_version, "warning": warning});
    let guard = crate::storage::lock::exclusive(&path);
    let result = if guard.was_taken() {
        crate::storage::atomic::append_line(&path, &event.to_string(), Policy::configured_for_operator())
    } else {
        Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, "the event log is held by another writer"))
    };
    if let Err(why) = result {
        let said = format!("Agent `{name}` update event could not be saved to {}: {why}. Check the file permissions and run `resolute agent status {name}` to see its recorded state.", path.display());
        eprintln!("{said}");
        crate::daemon::log::note(layout, &said);
    }
}

fn latest_memory_format_warning(layout: &Layout, name: &str) -> Result<Option<String>, String> {
    let path = layout.agents().join("updates.jsonl");
    let body = match std::fs::read_to_string(&path) {
        Ok(body) => body,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("{}: {err}", path.display())),
    };
    let mut warning = None;
    for (at, line) in body.lines().enumerate().filter(|(_, line)| !line.trim().is_empty()) {
        let event: serde_json::Value = match serde_json::from_str(line) {
            Ok(event) => event,
            Err(why) => { eprintln!("warning: {} line {} could not be read: {why}; readable memory warnings are still shown.", path.display(), at + 1); continue; }
        };
        if event["agent"] == name && event["status"] == "landed" {
            warning = event.get("warning").and_then(serde_json::Value::as_str).map(str::to_owned);
        }
    }
    Ok(warning)
}

pub fn land_held_updates(layout: &Layout) {
    let reading = match crate::agents::index::load(layout) {
        Ok(reading) => reading,
        Err(why) => { crate::daemon::log::note(layout, &format!("Held agent updates could not be read from {}: {why}. Repair the agent index before retrying.", crate::agents::index::path(layout).display())); return; }
    };
    for why in &reading.unread { crate::daemon::log::note(layout, &format!("Held agent updates cannot be determined from {}: {why}. Repair the agent index before retrying.", crate::agents::index::path(layout).display())); }
    for row in reading.records {
        if !row.update_waiting || row.state != crate::agents::lifecycle::State::Updating { continue; }
        let (running, unread) = update_blockers(layout, &row.agent);
        if !running.is_empty() || !unread.is_empty() { continue; }
        if let Some(agent) = crate::agents::identity::installed(layout).into_iter().find(|agent| agent.name == row.agent) {
            let _ = finish_update(layout, &agent, true);
        }
    }
}

fn version_not_recorded(name: &str, version: &str, why: &str) -> String {
    format!(
        "error: `{name}` {version} is in force, and the version its memory is now in could not \
         be recorded ({why}). The next `resolute agent update {name}` reads the loaded version \
         to decide whether to migrate its memory, so repair the agent index and run `resolute \
         agent activate {name}` again before updating it."
    )
}

pub const MIGRATION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);

pub fn migration_timeout(config: Option<&crate::config::Config>) -> std::time::Duration {
    config
        .and_then(|cfg| cfg.written_in_a_layer("limits.migration_timeout_secs"))
        .and_then(|entry| entry.node.as_integer())
        .filter(|secs| *secs > 0)
        .and_then(|secs| u64::try_from(secs).ok())
        .map(std::time::Duration::from_secs)
        .unwrap_or(std::time::Duration::ZERO)
}

enum MigrationFailed {
    PutBack(String),
    NotPutBack(String),
}

impl std::fmt::Display for MigrationFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MigrationFailed::PutBack(why) | MigrationFailed::NotPutBack(why) => f.write_str(why),
        }
    }
}

fn run_migration(
    install_dir: &std::path::Path,
    script: &str,
    layout: &Layout,
    agent: &str,
    from_version: &str,
) -> Result<Option<SetAside>, MigrationFailed> {
    let memory_dir = crate::agents::Partitions::agent_dir(layout, agent);
    let aside = memory_dir.with_file_name(format!(".{agent}.before-update"));
    let taken_from = memory_dir.with_file_name(format!(".{agent}.before-update.version"));
    let copying = memory_dir.with_file_name(format!(".{agent}.before-update.part"));
    put_back_what_an_earlier_update_left(&memory_dir, &aside, &taken_from, from_version)?;
    let _ = std::fs::remove_dir_all(&copying);
    let held = memory_dir.exists();
    if held {
        crate::storage::tree::copy_tree(&memory_dir, &copying)
            .and_then(|()| {
                crate::storage::atomic::write_replace(
                    &taken_from,
                    from_version.as_bytes(),
                    crate::storage::perms::Policy::configured_for_operator(),
                    crate::storage::perms::Class::Data,
                )
            })
            .and_then(|()| std::fs::rename(&copying, &aside))
            .map_err(|err| {
                MigrationFailed::PutBack(format!(
                    "the memory could not be copied aside first, so `{script}` was not run: {err}"
                ))
            })?;
    }
    let runs_in = crate::agents::identity::own_folder(layout, agent);
    let ran = std::fs::create_dir_all(&runs_in)
        .map_err(|err| format!("{} could not be made to run `{script}` in: {err}", runs_in.display()))
        .and_then(|()| migrate_in_place(install_dir, script, &memory_dir, &runs_in));
    match ran {
        Ok(()) => Ok(Some(SetAside { dir: aside, taken_from })),
        Err(why) if !held => Err(MigrationFailed::PutBack(why)),
        Err(why) => {
            let _ = std::fs::remove_dir_all(&memory_dir);
            match std::fs::rename(&aside, &memory_dir) {
                Ok(()) => {
                    let _ = std::fs::remove_file(&taken_from);
                    Err(MigrationFailed::PutBack(why))
                }
                Err(err) => Err(MigrationFailed::NotPutBack(format!(
                    "{why}. The memory could not be put back ({err}); what it held before \
                     the update is at {}, and the next `resolute agent update {agent}` puts \
                     it back before it runs",
                    aside.display()
                ))),
            }
        }
    }
}

fn put_back_what_an_earlier_update_left(
    memory_dir: &std::path::Path,
    aside: &std::path::Path,
    taken_from: &std::path::Path,
    from_version: &str,
) -> Result<(), MigrationFailed> {
    if !aside.is_dir() {
        return Ok(());
    }
    let recorded = crate::security::outbound::read_text_within(taken_from, 1024).ok();
    let recorded = recorded.as_deref().map(str::trim).filter(|version| !version.is_empty());
    let Some(recorded) = recorded else {
        return Err(MigrationFailed::NotPutBack(format!(
            "an earlier update of this agent did not finish and set its memory aside at {}, \
             but {} does not say which version that memory is from, so it is neither put \
             back nor removed and nothing was run. If it is the memory from before that \
             update, move it to {}; otherwise remove it, then run the update again",
            aside.display(),
            taken_from.display(),
            memory_dir.display()
        )));
    };
    if recorded != from_version {
        let _ = std::fs::remove_dir_all(aside);
        let _ = std::fs::remove_file(taken_from);
        return Ok(());
    }
    let cleared = match std::fs::remove_dir_all(memory_dir) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    };
    cleared
        .and_then(|()| std::fs::rename(aside, memory_dir))
        .map_err(|err| {
            MigrationFailed::NotPutBack(format!(
                "an earlier update of this agent did not finish, and the memory it set aside \
                 at {} could not be put back ({err}), so nothing was run. Move it to {} by \
                 hand, then update again",
                aside.display(),
                memory_dir.display()
            ))
        })?;
    let _ = std::fs::remove_file(taken_from);
    println!(
        "  An earlier update of this agent did not finish. Its memory is put back as it was \
         before that update, and the migration runs from there."
    );
    Ok(())
}

struct SetAside {
    dir: std::path::PathBuf,
    taken_from: std::path::PathBuf,
}

impl SetAside {
    fn discard_after_the_record(&self) {
        let _ = std::fs::remove_dir_all(&self.dir);
        let _ = std::fs::remove_file(&self.taken_from);
    }
}

const MOST_MIGRATION_SCRIPT_BYTES: usize = 128 * 1024;

fn migrate_in_place(
    install_dir: &std::path::Path,
    script: &str,
    memory_dir: &std::path::Path,
    runs_in: &std::path::Path,
) -> Result<(), String> {
    println!(
        "  Running the package's `{script}` against {}.",
        memory_dir.display()
    );

    let current_dir = std::env::current_dir().map_err(|why| format!("Migration configuration cannot be located: {why}. The operator must restore the working folder before retrying; the package script was not run."))?;
    let settings = crate::config::load_for_cwd(&current_dir).map_err(|why| format!("Migration configuration did not load: {why}. The operator must repair config.toml before retrying; the package script was not run."))?;

    let body = crate::security::outbound::read_text_within(&install_dir.join(script), MOST_MIGRATION_SCRIPT_BYTES as u64)
        .map_err(|err| format!("`{script}` could not be read from {}: {err}", install_dir.display()))?;
    if body.len() >= MOST_MIGRATION_SCRIPT_BYTES || body.contains('\0') {
        return Err(format!(
            "`{script}` is {} bytes or holds a NUL byte, and a migration script is passed whole to its \
             interpreter, which takes under {MOST_MIGRATION_SCRIPT_BYTES} bytes of text",
            body.len()
        ));
    }
    let mut command = match script.rsplit_once('.').map(|(_, kind)| kind) {
        Some("py") => std::process::Command::new("python3"),
        _ => std::process::Command::new("sh"),
    };
    command.arg("-c").arg(&body);
    if !script.ends_with(".py") {
        command.arg(script);
    }
    command.arg(memory_dir).current_dir(runs_in);
    let deadline = migration_timeout(Some(&settings));
    let egress = crate::security::egress::from_config(&settings);
    let _declared = crate::sandbox::run::declare_operator_memory_for_this_call(crate::sandbox::spawn::Mount { approved_roots: Vec::new(),
        source: memory_dir.to_path_buf(),
        access: crate::sandbox::spawn::Access::ReadWrite,
    });
    let completed = crate::sandbox::run::bounded_notifying(command, deadline, MIGRATION_TIMEOUT, &egress)
        .map_err(|err| format!("`{script}` could not be run: {err}"))?;
    if let Some(note) = completed.limit_note() { eprintln!("{script}: {note}"); }
    if completed.timed_out {
        return Err(format!(
            "`{script}` was still running after {}s",
            deadline.as_secs()
        ));
    }
    match completed.exit_code {
        Some(0) => Ok(()),
        Some(code) => Err(format!(
            "`{script}` exited {code}: {}",
            String::from_utf8_lossy(&completed.stderr).trim()
        )),
        None => Err(script_was_killed(script, &completed)),
    }
}

fn script_was_killed(script: &str, completed: &crate::sandbox::run::Completed) -> String {
    match completed.confinement_note() {
        Some(note) => format!("`{script}` was killed. {note}"),
        None => format!("`{script}` was killed before it finished"),
    }
}

fn clear_messages(
    layout: &Layout,
    agent: &str,
    confirmed: bool,
    answers: &mut dyn std::io::BufRead,
) -> ExitCode {
    let shown = crate::agents::bus::Queue::load(layout, agent);
    if shown.is_empty() {
        println!("No messages queued for `{agent}`, so there is nothing to clear.");
        return Exit::Success.into();
    }
    let count = shown.len();
    if !confirmed {
        println!(
            "This drops the {count} message(s) queued for `{agent}`; they are never \
             delivered. Type y to clear them, or anything else to keep them:"
        );
        let mut answer = String::new();
        if !matches!(answers.read_line(&mut answer), Ok(read) if read > 0) {
            eprintln!("Canceled: nothing was read from stdin, so nobody confirmed it. `--yes` confirms from a script.");
            return Exit::General.into();
        }
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            println!("Canceled. The {count} message(s) stay queued for `{agent}`.");
            return Exit::Success.into();
        }
    }
    let _held = crate::agents::bus::queue_lock(layout, agent);
    let mut queue = crate::agents::bus::Queue::load(layout, agent);
    let before = queue.len();
    queue.messages.retain(|held| !shown.messages.contains(held));
    let cleared = before - queue.len();
    let arrived = queue.len();
    match queue.save(layout, agent, Policy::configured_for_operator()) {
        Ok(()) => {
            println!("Cleared {cleared} message(s) queued for `{agent}`.");
            if cleared < count {
                println!(
                    "  {} of the {count} you were asked about had already left the queue, \
                     delivered or expired, before it was cleared.",
                    count - cleared
                );
            }
            if arrived > 0 {
                println!(
                    "  {arrived} message(s) that arrived after you were asked stay queued; \
                     run this again to clear them."
                );
            }
            Exit::Success.into()
        }
        Err(err) => {
            eprintln!("error: the queue for `{agent}` was not cleared: {err}");
            Exit::General.into()
        }
    }
}

fn messages_command(layout: &Layout, agent: &str) -> ExitCode {
    let queue = crate::agents::bus::Queue::load(layout, agent);
    if queue.is_empty() {
        println!("No messages queued for `{agent}`.");
        println!(
            "  Messages queue while an agent is asleep or paused, and are read into its \
             next wake."
        );
        return Exit::Success.into();
    }
    println!("{} message(s) queued for {agent}:\n", queue.len());
    let from_width = queue
        .messages
        .iter()
        .map(|held| crate::cli::table::cell(&(held.message.from)).display_columns())
        .chain(std::iter::once("FROM".len()))
        .max()
        .unwrap_or("FROM".len());
    println!("{:<from_width$} {:<10} {:<21} MESSAGE", "FROM", "TYPE", "SENT");
    for held in &queue.messages {
        println!(
            "{:<from_width$} {:<10} {:<21} {}",
            crate::cli::table::cell(&(held.message.from)),
            crate::cli::table::cell(held.message.message_type.as_str() ),
            crate::cli::table::cell(crate::events::clock::iso8601(held.sent_ts as i64) ),
            crate::cli::table::cell(one_line(&held.message.content) )
        );
    }
    println!("\nThey are delivered when `{agent}` next wakes.");
    Exit::Success.into()
}

fn one_line(text: &str) -> String {
    let clean = crate::cli::display_redaction::redact_display_text(text);
    let text = clean.as_str();
    let flat: String = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if flat.chars().count() > 60 {
        format!("{}...", flat.chars().take(57).collect::<String>())
    } else {
        flat
    }
}

fn package_on_disk(layout: &Layout, name: &str) -> bool {
    matches!(
        crate::agents::identity::package_of(layout, name),
        crate::agents::identity::Package::At(_)
    )
}

fn keys_its_own_partition(name: &str) -> bool {
    crate::agents::identity::is_its_own_key(name)
}

fn memory_clear_unlisted(layout: &Layout, name: &str, rest: &[&str], answers: &mut dyn std::io::BufRead) -> ExitCode {
    let unknown = || -> ExitCode {
        eprintln!("No agent named `{name}`. Run `resolute agent list`.");
        Exit::NotFound.into()
    };
    if let crate::agents::identity::Package::Unexaminable { why, kind } =
        crate::agents::identity::package_of(layout, name)
    {
        eprintln!(
            "error: whether `{name}` has a package cannot be told, so its memory was \
             not touched. {why}"
        );
        return unexaminable_exit(kind).into();
    }
    let partition = partition_of(layout, name);
    if let Err(why) = crate::agents::identity::check_agent_name(name) {
        if !keys_its_own_partition(name) {
            return unknown();
        }
        if matches!(partition, MemoryPartition::Absent) && !package_on_disk(layout, name) {
            return unknown();
        }
        println!("`{name}` is not a name an agent may have, because {why}.");
        if matches!(partition, MemoryPartition::Held(_)) {
            println!("  Its memory is still reached under that name, so it is not stranded.");
        }
    }
    match partition {
        MemoryPartition::Held(_) => memory_clear_command(layout, name, rest, answers),
        MemoryPartition::Unexaminable { why, kind } => {
            eprintln!(
                "error: whether `{name}` has a memory partition cannot be told, so \
                 nothing was deleted. {why}"
            );
            unexaminable_exit(kind).into()
        }
        MemoryPartition::Absent => match package_on_disk(layout, name) {
            true => {
                println!("`{name}` has no memory partition. Nothing to clear.");
                Exit::Success.into()
            }
            false => unknown(),
        },
    }
}

enum MemoryPartition {
    Held(std::path::PathBuf),
    Absent,
    Unexaminable {
        why: String,
        kind: std::io::ErrorKind,
    },
}

fn partition_of(layout: &Layout, agent: &str) -> MemoryPartition {
    let dir = crate::agents::Partitions::agent_dir(layout, agent);
    match std::fs::metadata(&dir) {
        Ok(_) if !crate::cli::catalog_cmd::holds_more_than_its_lock(&dir) && std::fs::read_dir(&dir).is_ok() => MemoryPartition::Absent,
        Ok(_) => MemoryPartition::Held(dir),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => MemoryPartition::Absent,
        Err(err) => MemoryPartition::Unexaminable {
            why: format!("{}: {err}", dir.display()),
            kind: err.kind(),
        },
    }
}

fn unexaminable_exit(kind: std::io::ErrorKind) -> Exit {
    match kind {
        std::io::ErrorKind::PermissionDenied => Exit::PermissionDenied,
        _ => Exit::General,
    }
}

fn memory_clear_command(layout: &Layout, agent: &str, rest: &[&str], answers: &mut dyn std::io::BufRead) -> ExitCode {
    let dir = match partition_of(layout, agent) {
        MemoryPartition::Held(dir) => dir,
        MemoryPartition::Absent => {
            println!("`{agent}` has no memory partition yet. Nothing to clear.");
            return Exit::Success.into();
        }
        MemoryPartition::Unexaminable { why, kind } => {
            eprintln!(
                "error: whether `{agent}` has a memory partition cannot be told, so nothing \
                 was deleted. {why}"
            );
            return unexaminable_exit(kind).into();
        }
    };
    let size = memory_size(layout, agent);
    println!("This deletes {agent}'s memory partition: {}.", size.text);
    println!("  {}", dir.display());
    println!(
        "  It cannot be undone, and it is the only operation in Resolute that deletes agent \
         memory - no lifecycle transition does."
    );

    if !rest.contains(&"--yes") {
        println!("\nType `{CLEAR_CONFIRMATION}` to confirm, or anything else to cancel:");
        let mut answer = String::new();
        if !matches!(answers.read_line(&mut answer), Ok(read) if read > 0) {
            eprintln!("Canceled: nothing was read from stdin, so nobody confirmed it. `--yes` confirms from a script.");
            return Exit::General.into();
        }
        if answer.trim() != CLEAR_CONFIRMATION {
            println!("Canceled. `{agent}`'s memory is untouched.");
            return Exit::Success.into();
        }
    }

    match crate::cli::catalog_cmd::clear_under_index_lock(&dir) {
        crate::cli::catalog_cmd::Cleared::Done => {}
        crate::cli::catalog_cmd::Cleared::NotHeld(kind) => {
            eprintln!(
                "error: `{agent}`'s memory index could not be held while it was cleared, so nothing was cleared rather than cleared under a write: {}. Try it again.",
                std::io::Error::from(kind)
            );
            return Exit::General.into();
        }
        crate::cli::catalog_cmd::Cleared::Failed(err) => {
            eprintln!("error: the memory partition was not removed: {err}");
            return Exit::General.into();
        }
    }
    for kept in [format!(".{agent}.before-update"), format!(".{agent}.before-update.part")] {
        let kept = dir.with_file_name(kept);
        if let Err(err) = std::fs::remove_dir_all(&kept)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("error: the memory partition was cleared, and the copy an interrupted update kept at {} was not: {err}. Remove it before updating `{agent}`, or the update puts it back.", kept.display());
            return Exit::General.into();
        }
    }
    if let Err(err) = std::fs::remove_file(dir.with_file_name(format!(".{agent}.before-update.version")))
        && err.kind() != std::io::ErrorKind::NotFound
    {
        eprintln!("error: the memory partition was cleared, and the record of an interrupted update was not removed: {err}.");
        return Exit::General.into();
    }
    match crate::agents::identity::check_agent_name(agent).is_ok() {
        true => println!("Cleared. `{agent}` starts its next session with no memory of its own."),
        false => println!(
            "Cleared. Nothing is filed under `{agent}` any more, and no agent may hold \
             that name, so nothing reads it again."
        ),
    }
    Exit::Success.into()
}

const CLEAR_CONFIRMATION: &str = "I understand";

fn being_uninstalled(layout: &Layout, name: &str) -> std::path::PathBuf {
    layout.root().join(format!(".agent-removing-{name}"))
}

fn uninstall_agent(
    layout: &Layout,
    agents: &[crate::agents::identity::Agent],
    name: &str,
    remove_folder: bool,
) -> ExitCode {
    #[cfg(test)]
    { uninstall_agent_checked(layout, agents, name, remove_folder, &|_| {}) }
    #[cfg(not(test))]
    { uninstall_agent_checked(layout, agents, name, remove_folder) }
}

fn uninstall_agent_checked(
    layout: &Layout,
    agents: &[crate::agents::identity::Agent],
    name: &str,
    remove_folder: bool, #[cfg(test)] after_step: &dyn Fn(&str),
) -> ExitCode {
    let path = match crate::agents::uninstall::uninstall_intent_path(layout, name) {
        Ok(path) => path,
        Err(why) => { eprintln!("No agent named `{name}`: it cannot be an agent's name ({why}), so nothing was uninstalled. Run `resolute agent list`."); return Exit::NotFound.into(); },
    };
    let held = crate::storage::lock::exclusive_within(&path, std::time::Duration::ZERO);
    if !held.was_taken() {
        eprintln!("The uninstall of `{name}` could not be held. Another process may be finishing it; the operator must retry after it finishes or repair the data root's permissions.");
        return Exit::General.into();
    }
    let pending = match crate::agents::uninstall::read_uninstall_intent(layout, name) {
        Ok(pending) => pending,
        Err(why) => { eprintln!("{why}"); return Exit::General.into(); },
    };
    if let Some(intent) = pending {
        #[cfg(test)] let finished = finish_uninstall_intent(layout, &intent, after_step);
        #[cfg(not(test))] let finished = finish_uninstall_intent(layout, &intent);
        return match finished {
            Ok(finished) => { println!("An uninstall of `{name}` was cut short; its removal is now finished."); report_agent_removal(layout, name, finished) },
            Err(why) => { eprintln!("The uninstall of `{name}` is still pending: {why}. The agent remains held out; repair the named files and retry `resolute agent uninstall {name}`."); Exit::General.into() },
        };
    }
    match crate::agents::identity::package_of(layout, name) {
        crate::agents::identity::Package::At(_) => {}
        crate::agents::identity::Package::Unexaminable { why, kind } => {
            eprintln!(
                "`{name}` was not uninstalled because whether it has a package cannot be \
                 told, and a removal that cannot see what it removes is not one. {why}"
            );
            return unexaminable_exit(kind).into();
        }
        crate::agents::identity::Package::Absent => {
            let declaring = match crate::cli::contribution_cmd::declaring(
                layout,
                crate::contribution::Kind::Agent,
                name,
            ) {
                Ok(declaring) => declaring,
                Err(why) => {
                    eprintln!(
                        "`{name}` was not uninstalled: {why} Repair its permissions and run this \
                         again."
                    );
                    return Exit::General.into();
                }
            };
            if let Some(under) = declaring.first() {
                eprintln!(
                    "{}",
                    crate::cli::contribution_cmd::stands_under(
                        crate::contribution::Kind::Agent,
                        name,
                        under
                    )
                );
                return Exit::NotFound.into();
            }
            match agents.iter().any(|a| a.name == name) {
                true => eprintln!(
                    "`{name}` is built into this binary and cannot be uninstalled. It has \
                     no package to remove. Install your own `{name}` to take precedence \
                     over it."
                ),
                false => {
                    if let Err(why) = crate::agents::identity::check_agent_name(name) {
                        eprintln!("No agent named `{name}`: it cannot be an agent's name ({why}), so nothing was uninstalled. Run `resolute agent list`.");
                        return Exit::NotFound.into();
                    }
                    let left = being_uninstalled(layout, name);
                    if left.exists() {
                        let folder = match own_folder_taken_away(layout, name, remove_folder) {
                            Ok(folder) => folder,
                            Err(why) => {
                                eprintln!("`{name}` was already uninstalled, and the folder it worked in could not be taken away: {why}. An agent installed under `{name}` again would find that folder as its own; repair its permissions and run this again.");
                                return Exit::General.into();
                            }
                        };
                        return match std::fs::remove_dir_all(&left) {
                            Ok(()) => {
                                println!(
                                    "`{name}` was already uninstalled. What that uninstall \
                                     could not delete, at {}, is deleted now.",
                                    left.display()
                                );
                                say_where_the_folder_went(layout, name, &folder);
                                Exit::Success.into()
                            }
                            Err(err) => {
                                eprintln!(
                                    "`{name}` was already uninstalled, and what that \
                                     uninstall left at {} still cannot be deleted: {err}. \
                                     Repair its permissions and run this again.",
                                    left.display()
                                );
                                unexaminable_exit(err.kind()).into()
                            }
                        };
                    }
                    eprintln!("No agent named `{name}`. Run `resolute agent list`.");
                    return Exit::NotFound.into();
                }
            }
            return Exit::General.into();
        }
    }
    let _changing = match crate::agents::index::update_lock(layout, name) {
        Ok(held) => held,
        Err(why) => { eprintln!("`{name}` was not uninstalled: {why}"); return Exit::General.into(); },
    };
    let state = match crate::agents::index::state_of(layout, name) {
        Ok(state) => state,
        Err(why) => {
            eprintln!(
                "`{name}` was not uninstalled because whether it is still in service \
                 cannot be read, and an agent taken out from under a session in flight \
                 drops that work. {why}"
            );
            return Exit::General.into();
        }
    };
    if state.armed() {
        eprintln!(
            "`{name}` is {} and is still in service, so it was not uninstalled. Run `resolute \
             agent terminate {name}` first - that is the state of an agent leaving \
             service, and it drains work in flight rather than dropping it.",
            state.as_str()
        );
        return Exit::General.into();
    }
    let (still_running, unread) = sessions_still_running(layout, name);
    if let Some(not_counted) = crate::cli::sessions_cmd::not_counted(&unread) {
        eprintln!(
            "`{name}` was not uninstalled: {not_counted} One of them may be running `{name}`, \
             and a session taken out from under reads a manifest, memory and budget that are \
             gone. Fix the log, or end that session first."
        );
        return Exit::General.into();
    }
    if !still_running.is_empty() {
        eprintln!(
            "`{name}` was not uninstalled: {} session(s) of it still running ({}), and a session \
             taken out from under reads a manifest, memory and budget that are gone. Run \
             `resolute agent uninstall {name}` again once they have ended, or stop one now \
             with `resolute kill <id>`.",
            still_running.len(),
            still_running.join(", ")
        );
        return Exit::General.into();
    }

    #[cfg(test)]
    after_step("before");
    if let Err(why) = crate::agents::index::read_every_row(layout) {
        eprintln!("`{name}` was not uninstalled because the index could not be read: {why}. Nothing was removed. Repair the agent index and run `resolute agent uninstall {name}` again.");
        return Exit::General.into();
    }
    let aside = being_uninstalled(layout, name);
    match std::fs::symlink_metadata(&aside) {
        Ok(_) => {
            eprintln!("Packages exist at both {} and {}. The operator must reconcile them before retrying; neither was deleted and nothing was removed.", crate::agents::identity::install_dir(layout, name).unwrap().display(), aside.display());
            return Exit::General.into();
        }
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => {},
        Err(why) => {
            eprintln!("{} could not be checked before uninstalling `{name}`: {why}. Nothing was removed. Repair its permissions and retry.", aside.display());
            return Exit::General.into();
        }
    }
    let folder_tail = match std::fs::symlink_metadata(crate::agents::identity::own_folder(layout, name)) {
        Ok(_) => Some(format!("{name}-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|duration| duration.as_nanos()).unwrap_or_default())),
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => None,
        Err(why) => { eprintln!("The working folder for `{name}` could not be checked: {why}. Nothing was removed."); return Exit::General.into(); },
    };
    let intent = crate::agents::uninstall::Intent { agent: name.to_string(), remove_folder, folder_tail };
    if let Err(why) = crate::agents::uninstall::write_uninstall_intent(layout, &intent) {
        eprintln!("{why}");
        return Exit::General.into();
    }
    #[cfg(test)] after_step("marked");
    #[cfg(test)] let finished = finish_uninstall_intent(layout, &intent, after_step);
    #[cfg(not(test))] let finished = finish_uninstall_intent(layout, &intent);
    let finished = match finished {
        Ok(finished) => finished,
        Err(why) => { eprintln!("The uninstall of `{name}` was recorded and could not be finished: {why}. The agent remains held out. The next daemon start retries it; the operator can repair the named files and run `resolute agent uninstall {name}` again."); return Exit::General.into(); },
    };
    report_agent_removal(layout, name, finished)
}

fn report_agent_removal(layout: &Layout, name: &str, finished: FinishedUninstall) -> ExitCode {
    let FinishedUninstall { revoked, closed, folder } = finished;
    println!("Removed `{name}`.\n  Removed its wake permission from {revoked} device key{} and closed {closed} open task{}. Completed task history is kept.", if revoked == 1 { "" } else { "s" }, if closed == 1 { "" } else { "s" });
    say_where_the_folder_went(layout, name, &folder);
    let teams = installed_teams(layout);
    for (team, package) in &teams.teams {
        if package.team.members.iter().any(|member| member.agent == name) {
            println!(
                "  Team `{team}` still names `{name}` as a member and reaches no one there \
                 until it is installed again; `resolute team uninstall {team}` removes the team."
            );
        }
    }
    if let Some(caveat) = teams.caveat() {
        println!("  {caveat}");
    }
    debug_assert!(!crate::agents::bundle::uninstall_deletes_memory());
    let installable = crate::agents::identity::check_agent_name(name).is_ok();
    if !installable {
        println!("  `{name}` is not a name an agent may have, so nothing installs under it again.");
    }
    if !keys_its_own_partition(name) {
        println!("  No memory is filed under that name, so none is left behind by this.");
        return Exit::Success.into();
    }
    match partition_of(layout, name) {
        MemoryPartition::Held(memory) => {
            println!("  Its memory is preserved at {}.", memory.display());
            if installable {
                println!("  Reinstalling `{name}` finds it again.");
            }
            println!("  `resolute agent memory clear {name}` is the only thing that deletes it.");
            Exit::Success.into()
        }
        MemoryPartition::Absent => Exit::Success.into(),
        MemoryPartition::Unexaminable { why, kind } => {
            eprintln!(
                "  `{name}` is uninstalled, and whether its memory is still on disk cannot \
                 be told, so this does not say it was deleted. {why}"
            );
            eprintln!(
                "  Repair the permissions above, then `resolute agent memory clear {name}` \
                 deletes it if it is there."
            );
            unexaminable_exit(kind).into()
        }
    }
}

struct FinishedUninstall {
    revoked: usize,
    closed: usize,
    folder: FolderWent,
}

fn preserve_uninstall_folder(layout: &Layout, intent: &crate::agents::uninstall::Intent) -> Result<Option<std::path::PathBuf>, String> {
    let own = crate::agents::identity::own_folder(layout, &intent.agent);
    let Some(tail) = &intent.folder_tail else {
        return match std::fs::symlink_metadata(&own) {
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Ok(meta) if meta.is_dir() && std::fs::read_dir(&own).is_ok_and(|mut read| read.next().is_none()) => {
                std::fs::remove_dir(&own).map_err(|why| why.to_string())?;
                if let Some(parent) = own.parent() { crate::agents::uninstall::sync_uninstall_directory(parent).map_err(|why| why.to_string())?; }
                Ok(None)
            }
            _ => Err(format!("A working folder appeared at {} after the uninstall was recorded. The operator must set it aside before retrying; it was not deleted.", own.display())),
        };
    };
    let kept = layout.root().join(SET_ASIDE_FOLDERS).join(tail);
    let exists = |path: &std::path::Path| -> Result<bool, String> {
        match std::fs::symlink_metadata(path) {
            Ok(_) => Ok(true),
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(why) => Err(format!("{} cannot be checked: {why}", path.display())),
        }
    };
    match (exists(&own)?, exists(&kept)?) {
        (true, false) => {
            std::fs::create_dir_all(kept.parent().unwrap()).map_err(|why| why.to_string())?;
            crate::agents::uninstall::sync_uninstall_directory(layout.root()).map_err(|why| why.to_string())?;
            std::fs::rename(&own, &kept).map_err(|why| format!("{} could not be set aside: {why}", own.display()))?;
            crate::agents::uninstall::sync_uninstall_directory(own.parent().unwrap()).map_err(|why| why.to_string())?;
            crate::agents::uninstall::sync_uninstall_directory(kept.parent().unwrap()).map_err(|why| why.to_string())?;
        }
        (true, true) => {
            if std::fs::symlink_metadata(&own).is_ok_and(|meta| meta.is_dir()) && std::fs::read_dir(&own).is_ok_and(|mut read| read.next().is_none()) {
                std::fs::remove_dir(&own).map_err(|why| why.to_string())?;
                crate::agents::uninstall::sync_uninstall_directory(own.parent().unwrap()).map_err(|why| why.to_string())?;
            } else {
                return Err(format!("Both {} and {} hold working data. The operator must reconcile them before retrying; both are preserved.", own.display(), kept.display()));
            }
        }
        (false, false) if intent.remove_folder => return Ok(Some(kept)),
        (false, false) => return Ok(None),
        (false, true) => {},
    }
    Ok(Some(kept))
}

fn delete_uninstall_remnant(path: &std::path::Path) -> Result<(), String> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(why) => return Err(format!("{} could not be checked before deletion: {why}", path.display())),
    };
    let deleted = if meta.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
    deleted.map_err(|why| format!("{} could not be deleted: {why}", path.display()))
}

fn finish_uninstall_intent(
    layout: &Layout,
    intent: &crate::agents::uninstall::Intent, #[cfg(test)] after_step: &dyn Fn(&str),
) -> Result<FinishedUninstall, String> {
    let name = &intent.agent;
    let revoked = crate::daemon::device_door::revoke_agent(layout.root(), name)
        .map_err(|why| format!("Wake permissions for `{name}` could not be revoked: {why}"))?;
    #[cfg(test)] after_step("permissions");
    let index = task_index(layout).map_err(|(why, _)| why)?;
    let closed = crate::agents::tasks::close_for_uninstalled_agent(&index, name, Policy::configured_for_operator())
        .map_err(|why| format!("The open tasks of `{name}` could not be closed: {why}"))?;
    #[cfg(test)] after_step("tasks");
    let kept = preserve_uninstall_folder(layout, intent)?;
    #[cfg(test)] after_step("folder");
    let dir = crate::agents::identity::install_dir(layout, name).ok_or_else(|| "The recorded agent name is not installable.".to_string())?;
    let aside = being_uninstalled(layout, name);
    match std::fs::symlink_metadata(&dir) {
        Ok(_) => {
            match std::fs::symlink_metadata(&aside) {
                Ok(_) => return Err(format!("Packages exist at both {} and {}. The operator must reconcile them before retrying; neither was deleted.", dir.display(), aside.display())),
                Err(why) if why.kind() == std::io::ErrorKind::NotFound => {},
                Err(why) => return Err(format!("{} could not be checked: {why}", aside.display())),
            }
            std::fs::rename(&dir, &aside).map_err(|why| format!("{} could not be moved out of service: {why}", dir.display()))?;
            crate::agents::uninstall::sync_uninstall_directory(dir.parent().unwrap()).map_err(|why| why.to_string())?;
            crate::agents::uninstall::sync_uninstall_directory(layout.root()).map_err(|why| why.to_string())?;
        }
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => {},
        Err(why) => return Err(format!("{} could not be checked: {why}", dir.display())),
    }
    #[cfg(test)] after_step("package");
    delete_uninstall_remnant(&aside)?;
    crate::agents::uninstall::sync_uninstall_directory(layout.root()).map_err(|why| why.to_string())?;
    #[cfg(test)] after_step("package-deleted");
    crate::agents::index::forget(layout, name, Policy::default()).map_err(|why| format!("The index row for `{name}` could not be removed: {why}"))?;
    #[cfg(test)] after_step("index");
    let folder = match (intent.remove_folder, kept) {
        (true, Some(kept)) => {
            delete_uninstall_remnant(&kept)?;
            if let Some(parent) = kept.parent().filter(|parent| parent.exists()) { crate::agents::uninstall::sync_uninstall_directory(parent).map_err(|why| why.to_string())?; }
            FolderWent::Deleted(crate::agents::identity::own_folder(layout, name))
        }
        (false, Some(kept)) => FolderWent::SetAside(kept),
        (false, None) if intent.folder_tail.is_some() => FolderWent::Missing(layout.root().join(SET_ASIDE_FOLDERS).join(intent.folder_tail.as_ref().unwrap())),
        (_, None) => FolderWent::Nowhere,
    };
    #[cfg(test)] after_step("folder-finished");
    crate::agents::uninstall::remove_uninstall_intent(layout, name)?;
    Ok(FinishedUninstall { revoked, closed, folder })
}

pub(crate) fn recover_agent_uninstalls(layout: &Layout) -> Vec<String> {
    let (names, mut notices) = match crate::agents::uninstall::uninstall_intent_names(layout) {
        Ok(listing) => listing,
        Err(why) => return vec![why],
    };
    for name in names {
        let path = match crate::agents::uninstall::uninstall_intent_path(layout, &name) { Ok(path) => path, Err(why) => { notices.push(why); continue; } };
        let held = crate::storage::lock::exclusive_within(&path, std::time::Duration::ZERO);
        if !held.was_taken() { notices.push(format!("An uninstall of `{name}` is still held by another process, or its record could not be locked. The agent remains held out until that removal finishes.")); continue; }
        let intent = match crate::agents::uninstall::read_uninstall_intent(layout, &name) { Ok(Some(intent)) => intent, Ok(None) => continue, Err(why) => { notices.push(why); continue; } };
        #[cfg(test)] let finished = finish_uninstall_intent(layout, &intent, &|_| {});
        #[cfg(not(test))] let finished = finish_uninstall_intent(layout, &intent);
        match finished {
            Ok(finished) => {
                let mut notice = format!("An uninstall of `{name}` was cut short; its removal is now finished. It was not registered or woken again.");
                if let FolderWent::Missing(path) = finished.folder {
                    notice.push_str(&format!(" The recorded working folder at {} is no longer present; no preserved copy is reported.", path.display()));
                }
                notices.push(notice);
            },
            Err(why) => notices.push(format!("An uninstall of `{name}` was cut short and could not be finished: {why}. The agent remains held out. The operator must repair the named files and retry `resolute agent uninstall {name}`.")),
        }
    }
    notices
}


fn budget_command(
    layout: &Layout,
    agents: &[crate::agents::identity::Agent],
    rest: &[&str],
) -> ExitCode {
    let (name, overriding) = match rest {
        ["override", name, ..] => (*name, true),
        [name, ..] => (*name, false),
        [] => {
            eprintln!(
                "usage: resolute agent budget <name>\n       \
                 resolute agent budget override <name> --amount <usd>"
            );
            return Exit::General.into();
        }
    };
    let Some(agent) = agents.iter().find(|a| a.name == name) else {
        eprintln!("No agent named `{name}`. Run `resolute agent list`.");
        return Exit::NotFound.into();
    };
    let now = crate::events::clock::now_iso8601();

    if overriding {
        let Some(raw) = flag_value(rest, "--amount") else {
            eprintln!("`budget override` needs `--amount <usd>`, e.g. `--amount 10.00`.");
            return Exit::General.into();
        };
        let Ok(amount) = raw.parse::<f64>() else {
            eprintln!("`{raw}` is not an amount. Use a number of dollars, e.g. 10.00.");
            return Exit::General.into();
        };
        if !amount.is_finite() {
            eprintln!("`{raw}` is not an amount of dollars. Use a plain number of them.");
            return Exit::General.into();
        }
        if amount < 0.0 {
            eprintln!("An override raises the limit; it cannot be negative.");
            return Exit::General.into();
        }
        let unkept = match crate::agents::index::set_budget_override(layout, name, amount, &now, Policy::default()) {
            Ok(unkept) => unkept,
            Err(err) => {
                eprintln!("error: {err}");
                return Exit::General.into();
            }
        };
        println!("Override of ${amount:.2} granted to {name} for the current period.");
        println!(
            "  The effective limit is the declared limit plus this amount, and it resets at the next period."
        );
        crate::security::trust_log::tell_whoever_acted_if_unkept(unkept);
        return Exit::Success.into();
    }

    let row = match crate::agents::index::row_of(layout, name) {
        Ok(row) => row,
        Err(why) => {
            eprintln!("What `{name}` has spent cannot be read. {why}");
            return Exit::General.into();
        }
    };
    let budget = &agent.budget;
    println!("{name} budget");
    if !budget.declared() {
        println!(
            "  no limit declared in {} - spend is recorded, nothing is enforced",
            crate::contribution::FILE
        );
    }
    let cfg = std::env::current_dir()
        .ok()
        .and_then(|cwd| crate::config::load_for_cwd(&cwd).ok());
    let (adapter, provider) =
        crate::gateway::usage::who_serves(layout, cfg.as_ref(), agent.runtime.declared_model());
    for (period, limit, spent, unreported) in [
        (
            crate::agents::access::Period::Daily,
            budget.daily_cost_limit,
            row.spend.today(&now),
            row.spend.unreported_today(&now),
        ),
        (
            crate::agents::access::Period::Monthly,
            budget.monthly_cost_limit,
            row.spend.this_month(&now),
            row.spend.unreported_this_month(&now),
        ),
    ] {
        let extra = row.spend.override_for(period, &now);
        let effective = crate::agents::access::effective_limit(limit, extra);
        let limit_text = match (effective, extra) {
            (Some(limit), Some(extra)) => {
                format!("${limit:.2} (declared + ${extra:.2} override)")
            }
            (Some(limit), None) => format!("${limit:.2}"),
            (None, _) => "none".to_string(),
        };
        let spent_text = match unreported {
            0 => format!("spent ${spent:.2}"),
            1 => format!("spent at least ${spent:.2} (1 turn's cost was not reported)"),
            turns => format!("spent at least ${spent:.2} ({turns} turns' costs were not reported)"),
        };
        println!(
            "  {:<8} {spent_text} of {}",
            crate::cli::table::cell(period.as_str() ),
            crate::cli::table::cell(&(limit_text))
        );
    }


    if crate::gateway::usage::self_hosted(&adapter, &provider) {
        println!("\nAnswers served by this agent's configured self-hosted model add no API fees and cannot reach the cost limit. Earlier cloud spend and cloud fallback answers still count.");
    }

    if let crate::agents::identity::BudgetEnforcement::Unenforceable { warning } =
        budget.enforcement(&adapter, &provider)
    {
        println!("\nwarning: {warning}");
    }
    println!(
        "\nRaise it for this period with `resolute agent budget override {name} --amount <usd>`."
    );
    Exit::Success.into()
}

fn access_command(
    layout: &Layout,
    agents: &[crate::agents::identity::Agent],
    rest: &[&str],
) -> ExitCode {
    let (verb, name) = match rest {
        [verb @ ("show" | "grant" | "revoke"), name, ..] => (*verb, *name),
        _ => {
            eprintln!(
                "usage: resolute agent access show <name>\n       \
                 resolute agent access grant|revoke <name> --projects <full path> | \
                 --can-message <agent> | --home-devices | --shared-memory"
            );
            return Exit::General.into();
        }
    };
    let Some(agent) = agents.iter().find(|a| a.name == name) else {
        eprintln!("No agent named `{name}`. Run `resolute agent list`.");
        return Exit::NotFound.into();
    };

    if verb != "show" {
        let project = flag_value(rest, "--projects");
        let peer = flag_value(rest, "--can-message");
        let devices = rest.contains(&"--home-devices");
        let shared = rest.contains(&"--shared-memory");
        if project.is_none() && peer.is_none() && !devices && !shared {
            eprintln!(
                "`access {verb}` needs a scope: `--projects <full path>`, `--can-message \
                 <agent>`, `--home-devices` or `--shared-memory`."
            );
            eprintln!(
                "  Note the plural: `--project` is a global flag that sets the working \
                 project directory, not a scope."
            );
            return Exit::General.into();
        }
        if let Some(project) = project
            && let Err(detail) = crate::agents::access::check_project_entry(project)
        {
            eprintln!("{detail}");
            return Exit::General.into();
        }
        let granting = verb == "grant";
        if granting
            && let Some(project) = project
            && let Err(refusal) = crate::daemon::workspace::check_for_a_grant(layout.root(), project)
        {
            eprintln!("Nothing was granted: a session of `{name}` could not start in `{project}`. {}", refusal.told());
            return Exit::General.into();
        }
        if !granting && let Some(project) = project {
            let held = match crate::agents::index::row_of(layout, name) {
                Ok(row) => row.overlay,
                Err(why) => {
                    eprintln!("What `{name}` has been granted cannot be read. {why}");
                    return Exit::General.into();
                }
            };
            let has_it = agent.access.projects.iter().any(|p| p == project)
                || held.granted_projects.iter().any(|p| p == project);
            if !has_it {
                eprintln!(
                    "`{name}` has no project `{project}` to revoke. Its projects are the \
                     ones `resolute agent access show {name}` lists."
                );
                return Exit::NotFound.into();
            }
        }
        let outcome = crate::agents::index::amend_access(
            layout,
            name,
            |overlay| {
                if let Some(project) = project {
                    let project = project.to_string();
                    overlay.granted_projects.retain(|held| *held != project);
                    overlay.revoked_projects.retain(|held| *held != project);
                    if granting {
                        overlay.granted_projects.push(project);
                    } else {
                        overlay.revoked_projects.push(project);
                    }
                }
                if devices {
                    overlay.home_devices = Some(granting);
                }
                if shared {
                    overlay.shared_memory = Some(granting);
                }
                if let Some(peer) = peer {
                    let peer = peer.to_string();
                    overlay.granted_can_message.retain(|held| *held != peer);
                    overlay.revoked_can_message.retain(|held| *held != peer);
                    if granting {
                        overlay.granted_can_message.push(peer);
                    } else {
                        overlay.revoked_can_message.push(peer);
                    }
                }
                if granting && project.is_some() {
                    crate::agents::identity::project_confinement_for_overlay(layout, agent, overlay)?;
                }
                Ok(())
            },
            Policy::default(),
        );
        if let Err(message) = outcome {
            eprintln!("error: {message}");
            return Exit::General.into();
        }
        let what = project
            .map(|p| format!("project `{p}`"))
            .or_else(|| peer.map(|p| format!("messaging `{p}`")))
            .or_else(|| devices.then(|| "home devices".to_string()))
            .or_else(|| shared.then(|| "the shared memory (the operator's `user` and `feedback` memories)".to_string()))
            .unwrap_or_default();
        println!(
            "{} {what} {} {name}.",
            if granting { "Granted" } else { "Revoked" },
            if granting { "to" } else { "from" }
        );
        println!(
            "  This is a runtime overlay on the agent index, not an edit to {}, and \
             it survives an update.",
            crate::contribution::FILE
        );
        if !granting
            && let Some(project) = project
            && let Some(said) = still_working(layout, name, Some(project), "a revoke refuses new sessions there, and does not reach these")
        {
            println!("  {said}");
        }
    }

    let effective = match crate::agents::identity::effective_access(layout, agent) {
        Ok(effective) => effective,
        Err(why) => {
            eprintln!("`{name}`'s effective access cannot be read. {why}");
            return Exit::General.into();
        }
    };
    if let Err(why) = crate::agents::identity::project_confinement(layout, agent) {
        eprintln!("`{name}`'s project confinement cannot be read. {why}");
        return Exit::General.into();
    }
    let peers_named = match crate::agents::identity::message_confinement(layout, agent) {
        Ok(named) => named,
        Err(why) => {
            eprintln!("who `{name}` may message cannot be read. {why}");
            return Exit::General.into();
        }
    };
    if verb != "show" {
        println!();
    }
    println!("{name} effective access");
    let own_folder = format!(
        "none - it works in its own folder only, {}",
        crate::agents::identity::own_folder(layout, name).display()
    );
    let until_granted = format!(
        "none - it works in its own folder, {}, until a project is granted",
        crate::agents::identity::own_folder(layout, name).display()
    );
    print_scope(
        "projects",
        &effective.projects,
        match effective.own_folder_only {
            true => &own_folder,
            false => &until_granted,
        },
    );
    println!(
        "  home_devices: {}",
        if effective.home_devices {
            "yes - it may call a tool a server or plugin declares a device"
        } else {
            "no - a device tool is refused in its sessions"
        }
    );
    println!(
        "  shared_memory: {}",
        if effective.shared_memory {
            "yes - it reads the memory every session shares, the operator's `user` and `feedback` memories"
        } else {
            "no - only the operator's own assistant reads the memory every session shares"
        }
    );
    print_scope(
        "can_message",
        &effective.can_message,
        match peers_named {
            false => "none declared - own team members only",
            true => "none - every peer it was given is revoked, so it messages nobody",
        },
    );
    let memory: Vec<String> = effective
        .can_read_memory
        .iter()
        .map(|grant| grant.to_entry())
        .collect();
    print_scope(
        "can_read_memory",
        &memory,
        "none declared - own partition and assigned project memory",
    );
    print_scope(
        "allowed_tools",
        agent.runtime.allowed_tools.as_deref().unwrap_or_default(),
        if agent.runtime.allowed_tools.is_none() { "all tools the session permits" } else { "none - the agent's list is explicitly empty" },
    );
    print_scope(
        "disallowed_tools",
        &agent.runtime.disallowed_tools,
        "none - deny always wins where it is set",
    );
    Exit::Success.into()
}

fn print_scope(label: &str, values: &[String], empty: &str) {
    if values.is_empty() {
        println!(
            "  {label:<17}{empty}",
            label = crate::cli::table::cell(label),
            empty = crate::cli::table::cell(empty)
        );
    } else {
        println!(
            "  {label:<17}{}",
            crate::cli::table::cell(values.join(", ") ),
            label = crate::cli::table::cell(label)
        );
    }
}

struct MemorySize {
    text: String,
    whole: bool,
}

fn entries_that(count: usize, one: &str, many: &str) -> String {
    match count {
        1 => format!("one entry that {one}"),
        count => format!("{count} entries that {many}"),
    }
}

fn count_into(listing: std::fs::ReadDir, bytes: &mut u64, unread: &mut usize, nested: &mut usize) {
    for item in listing {
        let Ok(item) = item else {
            *unread += 1;
            continue;
        };
        match item.file_type() {
            Ok(kind) if kind.is_file() => match item.metadata() {
                Ok(meta) => *bytes += meta.len(),
                Err(_) => *unread += 1,
            },
            Ok(kind) if kind.is_dir() => match std::fs::read_dir(item.path()) {
                Ok(below) => count_into(below, bytes, unread, nested),
                Err(_) => *unread += 1,
            },
            Ok(_) => *nested += 1,
            Err(_) => *unread += 1,
        }
    }
}

fn memory_size(layout: &Layout, agent: &str) -> MemorySize {
    let whole = |text: String| MemorySize { text, whole: true };
    let partial = |text: String| MemorySize { text, whole: false };
    let dir = crate::agents::Partitions::agent_dir(layout, agent);
    let listing = match std::fs::read_dir(&dir) {
        Ok(listing) => listing,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return whole("none written".to_string());
        }
        Err(err) => {
            return partial(format!(
                "size unknown, {} cannot be listed: {err}",
                dir.display()
            ));
        }
    };
    let mut bytes: u64 = 0;
    let mut unread: usize = 0;
    let mut nested: usize = 0;
    count_into(listing, &mut bytes, &mut unread, &mut nested);
    let mut uncounted: Vec<String> = Vec::new();
    if nested > 0 {
        uncounted.push(entries_that(
            nested,
            "is not a file and is not counted",
            "are not files and are not counted",
        ));
    }
    if unread > 0 {
        uncounted.push(entries_that(unread, "cannot be read", "cannot be read"));
    }
    if uncounted.is_empty() {
        return match bytes {
            0 => whole("none written".to_string()),
            bytes => whole(format!("{bytes} bytes in {}", dir.display())),
        };
    }
    let counted = match bytes {
        0 => format!("size unknown in {}", dir.display()),
        bytes => format!("at least {bytes} bytes in {}", dir.display()),
    };
    partial(format!("{counted}, and {}", uncounted.join(", and ")))
}

pub fn team(args: &[&str], home: std::path::PathBuf) -> ExitCode {
    let layout = Layout::at(home);
    let json = args.contains(&"--json");
    let args: Vec<&str> = args.iter().copied().filter(|arg| *arg != "--json").collect();

    match args.as_slice() {
        [] | ["list"] if json => {
            let scanned = installed_teams(&layout);
            let unread: Vec<&str> = scanned.unread.iter().map(|(_, why)| why.as_str()).collect();
            let agents = installed(&layout);
            let teams: Vec<serde_json::Value> = scanned
                .teams
                .iter()
                .map(|(name, package)| {
                    let members: Vec<serde_json::Value> = package
                        .team
                        .members
                        .iter()
                        .map(|member| {
                            serde_json::json!({
                                "agent": member.agent,
                                "role": member.role,
                                "reports_to": member.reports_to,
                                "installed": agents.iter().any(|agent| agent.name == member.agent),
                            })
                        })
                        .collect();
                    serde_json::json!({
                        "name": name,
                        "structure": if package.team.is_flat() { "flat" } else { "hierarchical" },
                        "members": members,
                    })
                })
                .collect();
            println!("{}", serde_json::json!({"teams": teams, "unreadable": unread}));
            match unread.is_empty() {
                true => Exit::Success.into(),
                false => Exit::General.into(),
            }
        }
        [verb, ..] if json => crate::cli::json_not_printed(&format!("team {verb}"), "`team list`"),
        [] | ["list"] => {
            let scanned = installed_teams(&layout);
            for (_, why) in &scanned.unread {
                eprintln!("! {why}");
            }
            let ended = match scanned.unread.is_empty() {
                true => Exit::Success,
                false => Exit::General,
            };
            let teams = &scanned.teams;
            if teams.is_empty() {
                println!("No teams installed.");
                println!("Teams live in {}.", layout.teams().display());
                return ended.into();
            }
            println!("{} team(s):\n", teams.len());
            for (name, package) in teams {
                println!(
                    "  {:<20} {} member(s)",
                    crate::cli::table::cell(name ),
                    crate::cli::table::cell(package.team.members.len() )
                );
            }
            ended.into()
        }
        ["show", name] if installed_teams(&layout).unread_team_named(name).is_some() => {
            let scanned = installed_teams(&layout);
            eprintln!(
                "Team `{name}` is installed and cannot be shown. {}",
                scanned.unread_team_named(name).unwrap_or_default()
            );
            Exit::General.into()
        }
        ["show", name] => match installed_teams(&layout)
            .teams
            .into_iter()
            .find(|(n, _)| n == name)
        {
            Some((name, package)) => {
                println!("{name}");
                println!(
                    "structure: {}",
                    if package.team.is_flat() {
                        "flat - every member is a peer"
                    } else {
                        "hierarchical"
                    }
                );
                println!("\nmembers:");
                let agents = installed(&layout);
                for member in &package.team.members {
                    let absent = match agents.iter().any(|agent| agent.name == member.agent) {
                        true => "",
                        false => "  (not installed)",
                    };
                    match &member.reports_to {
                        Some(boss) => {
                            println!(
                                "  {:<20} {:<16} reports to {boss}{absent}",
                                crate::cli::table::cell(&(member.agent)),
                                crate::cli::table::cell(&(member.role)),
                                boss = crate::cli::table::cell(boss)
                            )
                        }
                        None => println!(
                            "  {:<20} {}{absent}",
                            crate::cli::table::cell(&(member.agent)),
                            crate::cli::table::cell(&(member.role))
                        ),
                    }
                }
                Exit::Success.into()
            }
            None => {
                eprintln!("No team named `{name}`. Run `resolute team list`.");
                Exit::NotFound.into()
            }
        },
        ["tasks", name, ..] => {
            let scanned = installed_teams(&layout);
            if let Some(why) = scanned.unread_team_named(name) {
                eprintln!("Team `{name}` is installed and its tasks cannot be listed. {why}");
                return Exit::General.into();
            }
            if scanned.team_named(name).is_none() {
                eprintln!("No team named `{name}`. Run `resolute team list`.");
                return Exit::NotFound.into();
            }
            let members: Vec<String> = scanned
                .team_named(name)
                .map(|package| {
                    package
                        .team
                        .members
                        .iter()
                        .map(|member| member.agent.clone())
                        .collect()
                })
                .unwrap_or_default();

            let rest = &args[2..];
            let only_agent = flag_value(rest, "--agent");
            let now = crate::events::clock::now_iso8601();
            let index = match task_index(&layout) {
                Ok(index) => index,
                Err((why, exit)) => {
                    eprintln!("{why}");
                    return exit.into();
                }
            };
            sweep_expired(&index, &now);
            let held = match held_tasks(&index) {
                Ok(held) => held,
                Err((why, exit)) => {
                    eprintln!("{why}");
                    return exit.into();
                }
            };
            let found: Vec<_> = held
                .records
                .iter().filter(|&record| members.contains(&record.assignee))
                .filter(|record| only_agent.is_none_or(|agent| record.assignee == agent))
                .filter(|record| {
                    let state = record.state(&now);
                    let active = state == TaskState::Assigned;
                    if rest.contains(&"--active") {
                        active
                    } else if rest.contains(&"--completed") {
                        matches!(state, TaskState::Completed | TaskState::Failed)
                    } else {
                        true
                    }
                })
                .cloned()
                .collect();

            if found.is_empty() {
                if !held.every_line_read() {
                    partial_index_notice(&index, &held, false);
                    return Exit::CleanupNeeded.into();
                }
                println!("No tasks for `{name}`.");
                println!("Assign one with `resolute task assign <agent> <description>`.");
                return Exit::Success.into();
            }
            let task_width = found
                .iter()
                .map(|record| crate::cli::table::cell(&(record.task_id)).display_columns())
                .chain(std::iter::once("TASK".len()))
                .max()
                .unwrap_or("TASK".len());
            let assignee_width = found
                .iter()
                .map(|record| crate::cli::table::cell(&(record.assignee)).display_columns())
                .chain(std::iter::once("ASSIGNEE".len()))
                .max()
                .unwrap_or("ASSIGNEE".len());
            println!(
                "{:<task_width$} {:<assignee_width$} {:<10} DESCRIPTION", "TASK", "ASSIGNEE", "STATE");
            for record in &found {
                println!(
                    "{:<task_width$} {:<assignee_width$} {:<10} {}",
                    crate::cli::table::cell(&(record.task_id)),
                    crate::cli::table::cell(&(record.assignee)),
                    crate::cli::table::cell(state_word(record.state(&now)) ),
                    crate::cli::table::cell(&(record.description))
                );
            }
            expiry_note(&found, &now);
            partial_index_notice(&index, &held, true);
            if held.every_line_read() {
                Exit::Success.into()
            } else {
                Exit::CleanupNeeded.into()
            }
        }
        ["install", path] => install_team(&layout, path),
        ["uninstall", name] => {
            let Some(dir) = crate::storage::child_named(&layout.teams(), name) else {
                eprintln!("No team named `{name}`. Run `resolute team list`.");
                return Exit::NotFound.into();
            };
            match std::fs::metadata(&dir) {
                Ok(held) if held.is_dir() => {}
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                    eprintln!(
                        "`{name}` was not removed because what is at {} cannot be told: {err}",
                        dir.display()
                    );
                    return unexaminable_exit(err.kind()).into();
                }
                _ => {
                    eprintln!("No team named `{name}`. Run `resolute team list`.");
                    return Exit::NotFound.into();
                }
            }
            match crate::storage::remove_whole(&dir, layout.root(), "team", &dir.join(crate::skills::install::UPDATE_GUARD_FILE)) {
                Ok(removed) => {
                    if let Some(left) = removed.left(name) {
                        eprintln!("{left}");
                        return Exit::General.into();
                    }
                }
                Err(refused) => {
                    eprintln!("{}", refused.said(name, &dir));
                    return unexaminable_exit(refused.kind()).into();
                }
            }
            println!("Removed team `{name}`.");
            debug_assert!(!crate::agents::orchestration::uninstall_removes_agents());
            println!("  Its agents are untouched - `resolute agent list`.");
            Exit::Success.into()
        }
        _ => {
            if let Some(said) = crate::cli::help_cmd::not_a_command("team", &args) {
                eprintln!("{said}");
            }
            eprintln!(
                "usage: resolute team list | show <name> | tasks <name>\n       \
                 resolute team install <path> | uninstall <name>"
            );
            Exit::General.into()
        }
    }
}

fn install_team(layout: &Layout, path: &str) -> ExitCode {
    let from = std::path::Path::new(path);
    let manifest = if from.is_dir() {
        from.join(crate::agents::team::MANIFEST_FILE)
    } else {
        from.to_path_buf()
    };
    let body = match crate::security::outbound::read_text_within(&manifest, MOST_MANIFEST_BYTES) {
        Ok(body) => body,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("No team manifest at {}.", manifest.display());
            return Exit::NotFound.into();
        }
        Err(err) => {
            eprintln!("{} cannot be read as a team manifest: {} Give the path of a team package whose manifest is a readable text file within the size limit.", manifest.display(), crate::security::outbound::said_whole(&err));
            return Exit::General.into();
        }
    };
    let dir_name = manifest
        .parent()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let package = match crate::agents::team::load(&dir_name, &body) {
        Ok(package) => package,
        Err(err) => {
            eprintln!("{err}");
            return Exit::General.into();
        }
    };
    if let Some(cycle) = crate::agents::team::reporting_cycle(&package.team) {
        eprintln!(
            "Team `{}` has a circular reporting chain: {}.",
            package.team.name,
            cycle.join(" -> ")
        );
        return Exit::General.into();
    }
    let mut missing_member = false;
    let known = crate::agents::builtin::known(layout);
    for member in &package.team.members {
        if !known.iter().any(|a| a.name == member.agent) {
            missing_member = true;
            eprintln!(
                "warning: {}",
                crate::agents::orchestration::missing_member_warning(
                    &package.team.name,
                    &member.agent
                )
            );
        }
    }
    if missing_member && crate::agents::orchestration::missing_member_is_fatal() {
        eprintln!(
            "Team `{}` was not installed: a member agent is not installed yet.",
            package.team.name
        );
        return Exit::General.into();
    }

    let installed_at = crate::agents::orchestration::team_manifest(layout, &package.team.name);
    match crate::security::outbound::read_text_within(&installed_at, MOST_MANIFEST_BYTES) {
        Ok(held) if held == body => {
            println!(
                "Team `{}` is already installed from this manifest. Nothing changed.",
                package.team.name
            );
            return Exit::Success.into();
        }
        Ok(held) if crate::agents::team::load(&package.team.name, &held).is_err() => {
            println!(
                "The team file at {} does not load as a team, so this install replaces it.",
                installed_at.display()
            );
        }
        Ok(_) => {
            eprintln!(
                "A team named `{name}` is already installed, from a different manifest, and \
                 a team's name is its identity, so this one was not installed over it. \
                 `resolute team uninstall {name}` removes the installed one and leaves its \
                 agents alone; then install this one.",
                name = package.team.name
            );
            return Exit::General.into();
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            eprintln!(
                "Team `{}` was not installed: whether one of that name is already installed \
                 cannot be told, because {} cannot be read ({err}).",
                package.team.name,
                installed_at.display()
            );
            return Exit::General.into();
        }
    }

    let target = crate::agents::orchestration::team_dir(layout, &package.team.name);
    if let Err(err) = std::fs::create_dir_all(&target) {
        eprintln!("error: cannot create {}: {err}", target.display());
        return Exit::General.into();
    }
    if let Err(err) = crate::storage::atomic::write_replace(
        &crate::agents::orchestration::team_manifest(layout, &package.team.name),
        body.as_bytes(),
        Policy::configured_for_operator(),
        crate::storage::perms::Class::Data,
    ) {
        eprintln!("error: cannot write the manifest: {err}");
        return Exit::General.into();
    }

    println!(
        "Installed team {} with {} member(s). Active.",
        package.team.name,
        package.team.members.len()
    );
    println!(
        "  `resolute team tasks {}` shows their work.",
        package.team.name
    );
    Exit::Success.into()
}

fn declared_team_lines(layout: &Layout, agent: &crate::agents::identity::Agent) -> Vec<String> {
    let declared = &agent.team;
    let scanned = installed_teams(layout);
    let listing: Vec<String> = scanned
        .teams_holding(&agent.name)
        .into_iter()
        .map(|package| package.team.name.clone())
        .collect();
    let mut lines = Vec::new();
    let mut on = match listing.is_empty() {
        true => "no installed team lists it".to_string(),
        false => listing.join(", "),
    };
    if let Some(caveat) = scanned.caveat() {
        on = format!("{on}. {caveat}");
    }
    match declared.name.as_deref().filter(|name| !name.trim().is_empty()) {
        None => lines.push(format!("team:             {on}")),
        Some(name) if listing.iter().any(|team| team == name) => {
            lines.push(format!("team:             {on}"));
        }
        Some(name) => lines.push(format!(
            "team:             {on}. Its manifest names `{name}`, which is only a label: \
             membership, and messaging by team, come from a team's own team.toml."
        )),
    }
    if let Some(reports_to) = declared.reports_to.as_deref().filter(|r| !r.trim().is_empty()) {
        lines.push(format!("reports to:       {reports_to}"));
    }
    if !declared.peers.is_empty() {
        lines.push(format!("peers:            {}", declared.peers.join(", ")));
    }
    lines
}

fn the_team_it_went_through(
    through: Option<crate::agents::team::TeamPackage>,
    scanned: &crate::agents::team::Installed,
    assignee: &str,
) -> Option<crate::agents::team::TeamPackage> {
    through.or_else(|| scanned.teams_holding(assignee).into_iter().next().cloned())
}

fn installed_teams(layout: &Layout) -> crate::agents::team::Installed {
    crate::agents::team::teams_on_disk(layout)
}

pub fn task(args: &[&str], home: std::path::PathBuf) -> ExitCode {
    let layout = Layout::at(home);
    let index = match task_index(&layout) {
        Ok(index) => index,
        Err((why, exit)) => {
            eprintln!("{why}");
            return exit.into();
        }
    };
    let now = crate::events::clock::now_iso8601();
    let json = args.contains(&"--json");
    let args: Vec<&str> = args.iter().copied().filter(|arg| *arg != "--json").collect();
    let args = args.as_slice();
    if json && !matches!(args, [] | ["list", ..]) {
        return crate::cli::json_not_printed(
            &format!("task {}", args.first().copied().unwrap_or_default()),
            "`task list`",
        );
    }

    match args {
        [] | ["list", ..] => {
            sweep_expired(&index, &now);
            let rest = args.strip_prefix(&["list"]).unwrap_or(&[]);
            let expired_only = rest.contains(&"--expired");
            let since = match flag_value(rest, "--since").map(|raw| since_epoch(raw, now_epoch() as i64)) {
                None => None,
                Some(Ok(from)) => Some(from),
                Some(Err(why)) => {
                    eprintln!("{why}");
                    return Exit::General.into();
                }
            };
            let limit = match flag_value(rest, "--limit") {
                None => 50,
                Some(raw) => match raw.parse::<usize>() {
                    Ok(limit) if limit > 0 => limit,
                    _ => {
                        eprintln!("`{raw}` is not a number of tasks. `--limit` takes a positive whole number.");
                        return Exit::General.into();
                    }
                },
            };

            let held = match held_tasks(&index) {
                Ok(held) => held,
                Err((why, exit)) => {
                    eprintln!("{why}");
                    return exit.into();
                }
            };
            let mut found: Vec<_> = held
                .records
                .iter().filter(|&record| !expired_only || record.state(&now) == TaskState::Expired)
                .filter(|record| {
                    since.is_none_or(|from| {
                        crate::events::clock::epoch_from_iso8601(&record.assigned_ts)
                            .is_some_and(|assigned| assigned >= from)
                    })
                })
                .cloned()
                .collect();
            found.sort_by(|a, b| b.assigned_ts.cmp(&a.assigned_ts));
            found.truncate(limit);

            if json {
                let tasks: Vec<serde_json::Value> = found
                    .iter()
                    .map(|record| {
                        let mut row = serde_json::from_str::<serde_json::Value>(&record.to_json())
                            .unwrap_or_default();
                        row["state"] = serde_json::Value::from(record.state(&now).as_str());
                        row
                    })
                    .collect();
                println!(
                    "{}",
                    serde_json::json!({"tasks": tasks, "whole": held.every_line_read()})
                );
                if !held.every_line_read() {
                    partial_index_notice(&index, &held, true);
                    return Exit::CleanupNeeded.into();
                }
                return Exit::Success.into();
            }

            if found.is_empty() {
                if !held.every_line_read() {
                    partial_index_notice(&index, &held, false);
                    return Exit::CleanupNeeded.into();
                }
                println!("No tasks.");
                println!("Assign one with `resolute task assign <agent> <description>`.");
                return Exit::Success.into();
            }
            println!(
                "{:<12} {:<10} {:<10} {:<9} DESCRIPTION", "TASK", "ASSIGNEE", "STATE", "PRIORITY");
            for record in &found {
                println!(
                    "{:<12} {:<10} {:<10} {:<9} {}",
                    crate::cli::table::cell(&(record.task_id)),
                    crate::cli::table::cell(&(record.assignee)),
                    crate::cli::table::cell(state_word(record.state(&now)) ),
                    crate::cli::table::cell(record.priority.as_str() ),
                    crate::cli::table::cell(&(record.description))
                );
            }
            expiry_note(&found, &now);
            partial_index_notice(&index, &held, true);
            if held.every_line_read() {
                Exit::Success.into()
            } else {
                Exit::CleanupNeeded.into()
            }
        }
        ["assign", assignee, rest @ ..] if !rest.is_empty() && !rest[0].starts_with("--") => {
            let split = rest
                .iter()
                .position(|arg| arg.starts_with("--"))
                .unwrap_or(rest.len());
            let description = rest[..split].join(" ");
            sweep_expired(&index, &now);
            assign_command(
                &layout,
                &index,
                assignee,
                &description,
                &rest[split..],
                &now,
            )
        }
        ["cancel", id] => {
            if let Some(message) = malformed_task_id(id) {
                eprintln!("{message}");
                return Exit::General.into();
            }
            sweep_expired(&index, &now);
            let held = match crate::agents::tasks::try_load(&index) {
                Ok(held) => held,
                Err(err) => {
                    eprintln!(
                        "error: {err}\n  A cancellation reads every task and writes them \
                         all back, so canceling from a partial reading would drop the \
                         records it could not read. Nothing was canceled."
                    );
                    return unread_index_exit(&err).into();
                }
            };
            let Some(record) = held.into_iter().find(|record| record.task_id == *id) else {
                eprintln!("No task `{id}`. Run `resolute task list`.");
                return Exit::NotFound.into();
            };
            if record.completed_ts.is_some() {
                eprintln!(
                    "`{id}` is already {} and cannot be canceled.",
                    state_word(record.state(&now))
                );
                return Exit::General.into();
            }
            let completion = crate::agents::team::cancellation(&record.task_id, &record.assignee);
            let held = crate::config::load_for_cwd(layout.root()).ok();
            match write_completion_event(&layout, &held, &record, &completion, &now) {
                Ok(session) => {
                    let _ = session;
                }
                Err(message) => {
                    eprintln!("error: the task was not canceled: {message}");
                    return Exit::General.into();
                }
            }
            match crate::agents::tasks::record_completed(
                &index,
                &completion,
                &now,
                Policy::configured_for_operator(),
            ) {
                Ok(true) => {
                    println!("Canceled {id}.");
                    if let Some(said) = still_working(&layout, &record.assignee, None, "a cancel is not sent to them, so one working this task keeps going") {
                        println!("  {said}");
                    }
                    Exit::Success.into()
                }
                Ok(false) => {
                    eprintln!("No task `{id}` in the index.");
                    Exit::NotFound.into()
                }
                Err(err) => {
                    eprintln!(
                        "error: {id} was canceled and the task index was not updated: \
                         {err}\n  The cancellation is in the session log, so \
                         `resolute doctor --fix` rebuilds the index from it once the \
                         index can be read and written. Running this command again \
                         writes a second cancellation."
                    );
                    unread_index_exit(&err).into()
                }
            }
        }
        ["show", id] => {
            if let Some(message) = malformed_task_id(id) {
                eprintln!("{message}");
                return Exit::General.into();
            }
            sweep_expired(&index, &now);
            let held = match held_tasks(&index) {
                Ok(held) => held,
                Err((why, exit)) => {
                    eprintln!("{why}");
                    return exit.into();
                }
            };
            let Some(record) = held
                .records
                .iter().find(|&record| record.task_id == *id).cloned()
            else {
                if !held.every_line_read() {
                    partial_index_notice(&index, &held, false);
                    eprintln!(
                        "  So `{id}` is not being reported as absent: it was not found in \
                         the part of the index that reads."
                    );
                    return Exit::CleanupNeeded.into();
                }
                eprintln!("No task `{id}`. Run `resolute task list`.");
                return Exit::NotFound.into();
            };
            println!(
                "{:<13}{}",
                "task",
                crate::cli::table::cell(&(record.task_id))
            );
            println!(
                "{:<13}{}",
                "state",
                crate::cli::table::cell(state_word(record.state(&now)) )
            );
            println!(
                "{:<13}{}",
                "assigner",
                crate::cli::table::cell(&(record.assigner))
            );
            println!(
                "{:<13}{}",
                "assignee",
                crate::cli::table::cell(&(record.assignee))
            );
            println!(
                "{:<13}{}",
                "priority",
                crate::cli::table::cell(record.priority.as_str() )
            );
            println!(
                "{:<13}{}",
                "assigned",
                crate::cli::table::cell(&(record.assigned_ts))
            );
            if let Some(team) = &record.team {
                println!(
                    "{:<13}{team}",
                    "team",
                    team = crate::cli::table::cell(team)
                );
            }
            if let Some(deadline) = record.deadline {
                println!(
                    "{:<13}{deadline}",
                    "deadline",
                    deadline = crate::cli::table::cell(crate::events::clock::iso8601(deadline))
                );
            }
            if let Some(completed) = &record.completed_ts {
                println!(
                    "{:<13}{completed}",
                    "completed",
                    completed = crate::cli::table::cell(completed)
                );
            }
            if let Some(session) = &record.assigner_session {
                println!(
                    "{:<13}{session}",
                    "assigner ses",
                    session = crate::cli::table::cell(session)
                );
            }
            if let Some(session) = &record.assignee_session {
                println!(
                    "{:<13}{session}",
                    "assignee ses",
                    session = crate::cli::table::cell(session)
                );
            }
            println!(
                "{:<13}{}",
                "description",
                crate::cli::table::cell(&(record.description))
            );
            if let Some(result) = &record.result {
                println!(
                    "{:<13}{result}",
                    "result",
                    result = crate::cli::table::cell(result)
                );
            }
            partial_index_notice(&index, &held, true);
            if held.every_line_read() {
                Exit::Success.into()
            } else {
                Exit::CleanupNeeded.into()
            }
        }
        _ => {
            if let Some(said) = crate::cli::help_cmd::not_a_command("task", args) {
                eprintln!("{said}");
            }
            eprintln!(
                "usage: resolute task list [--expired] [--since <ts>] [--limit <n>]\n       \
                 resolute task show <task_id>\n       \
                 resolute task assign <agent> <description> [--from <agent>] \
                 [--priority low|normal|high|urgent] [--deadline <date or date and time, UTC>]\n       \
                 resolute task cancel <task_id>"
            );
            Exit::General.into()
        }
    }
}

fn malformed_task_id(id: &str) -> Option<String> {
    if crate::agents::orchestration::valid_task_id(id) {
        return None;
    }
    Some(format!(
        "`{id}` is not a task id. A task id has the form `{}<8 hex digits>`, \
         e.g. `t_4a2b3c9d`. Run `resolute task list` to see the ids you have.",
        crate::agents::orchestration::TASK_ID_PREFIX,
    ))
}

fn assign_command(
    layout: &Layout,
    index: &std::path::Path,
    assignee: &str,
    description: &str,
    rest: &[&str],
    now: &str,
) -> ExitCode {
    if !crate::agents::builtin::exists(layout, assignee) {
        eprintln!("No agent named `{assignee}` is installed. Run `resolute agent list`.");
        return Exit::NotFound.into();
    }
    let assigner = flag_value(rest, "--from").unwrap_or(crate::agents::team::OPERATOR);
    if assigner != crate::agents::team::OPERATOR
        && !crate::agents::builtin::exists(layout, assigner)
    {
        eprintln!(
            "No agent named `{assigner}` is installed, so it cannot assign anything. \
             Run `resolute agent list`, or drop `--from` to assign as the operator."
        );
        return Exit::NotFound.into();
    }
    let priority = match flag_value(rest, "--priority") {
        None => crate::agents::tasks::Priority::Normal,
        Some(raw) => match crate::agents::tasks::Priority::parse(raw) {
            Some(priority) => priority,
            None => {
                eprintln!("`{raw}` is not a priority. Use low, normal, high or urgent.");
                return Exit::General.into();
            }
        },
    };
    let asked_deadline = match flag_value(rest, "--deadline") {
        None => None,
        Some(raw) => match crate::agents::tasks::parse_deadline(raw) {
            Ok(at) => Some(at),
            Err(why) => {
                eprintln!("{why} No task was assigned.");
                return Exit::General.into();
            }
        },
    };

    let index_held = match crate::agents::tasks::hold_index(index) {
        Ok(held) => held,
        Err(err) => {
            eprintln!("error: the task was not assigned: {err}");
            return unread_index_exit(&err).into();
        }
    };
    let scanned = installed_teams(layout);
    let assigner_teams: Vec<crate::agents::team::TeamPackage> =
        scanned.teams_holding(assigner).into_iter().cloned().collect();
    let mut through: Option<crate::agents::team::TeamPackage> = None;
    if assigner != crate::agents::team::OPERATOR {
        if assigner_teams.is_empty()
            && let Some(caveat) = scanned.caveat()
        {
            eprintln!(
                "`{assigner}` is on no team that could be read, and every delegation rule \
                 is scoped to one. {caveat} Nothing was assigned; repair the file and \
                 assign again."
            );
            return Exit::General.into();
        }
        if assigner_teams.is_empty() {
            eprintln!(
                "`{assigner}` is on no team, and every delegation rule is scoped to one, \
                 so it cannot assign tasks. Add it to a `team.toml` `[[member]]` and install \
                 the team with `resolute team install <dir>`."
            );
            return Exit::General.into();
        }
        let active = match active_tasks(index, assignee, now) {
            Ok(active) => active,
            Err((why, exit)) => {
                eprintln!(
                    "{why}\n  The delegation limit is counted from the tasks the index \
                     holds, so a reading that stopped part way could admit an assignment \
                     the team's policy refuses. No task was assigned."
                );
                return exit.into();
            }
        };
        let allowed = match crate::agents::identity::can_message(layout, assigner) {
            Ok(allowed) => allowed,
            Err(why) => {
                eprintln!("Who `{assigner}` may message cannot be read. {why}");
                return Exit::General.into();
            }
        };
        let mut ordered: Vec<&crate::agents::team::TeamPackage> = assigner_teams.iter().collect();
        ordered.sort_by_key(|package| !package.team.contains(assignee));
        let mut first_refusal = None;
        for package in ordered {
            match crate::agents::team::may_delegate(
                &package.team,
                &package.policy,
                assigner,
                assignee,
                active,
                &allowed,
            ) {
                Ok(()) => {
                    through = Some(package.clone());
                    break;
                }
                Err(refused) => {
                    first_refusal.get_or_insert(refused);
                }
            }
        }
        if through.is_none() {
            if let Some(refused) = first_refusal {
                eprintln!("{refused}");
            }
            if let Some(caveat) = scanned.caveat() {
                eprintln!("  {caveat} A team the two share may be among them.");
            }
            return Exit::General.into();
        }
    }

    let taken = match crate::agents::tasks::try_ids(index) {
        Ok(taken) => taken,
        Err(err) => {
            eprintln!(
                "error: {err}\n  A task id is drawn from the ids the index already holds, \
                 so drawing one from a partial reading of it could hand out an id that is \
                 taken. No task was assigned."
            );
            return unread_index_exit(&err).into();
        }
    };
    let task_id = match crate::agents::tasks::new_task_id(&taken) {
        Ok(id) => id,
        Err(message) => {
            eprintln!("error: {message}");
            return Exit::General.into();
        }
    };

    let assignee_team = the_team_it_went_through(through, &scanned, assignee);

    let deadline = match asked_deadline {
        Some(at) => Some(crate::events::clock::iso8601(at)),
        None => assignee_team.as_ref().and_then(|package| {
            let started = crate::events::clock::epoch_from_iso8601(now)?;
            Some(crate::events::clock::iso8601(
                started + package.policy.task_timeout_sec as i64,
            ))
        }),
    };

    let assignment = crate::agents::team::TaskAssignment {
        task_id: task_id.clone(),
        assigner: assigner.to_string(),
        assignee: assignee.to_string(),
        description: description.to_string(),
        priority: priority.rank(),
        deadline,
    };

    let team = assignee_team
        .as_ref()
        .map(|package| package.team.name.clone());
    let mut record = crate::agents::tasks::TaskRecord::assigned(&assignment, team.as_deref(), now);

    let held = crate::config::load_for_cwd(layout.root()).ok();
    let session_id = match write_assignment_event(layout, &held, &assignment, &record) {
        Ok(id) => id,
        Err(message) => {
            eprintln!("error: the task was not assigned: {message}");
            return Exit::General.into();
        }
    };
    record.assigner_session = Some(session_id);

    let recorded = crate::agents::tasks::record_assigned_held(index, &record, Policy::configured_for_operator());
    drop(index_held);
    if let Err(err) = recorded {
        eprintln!(
            "error: the task was not assigned: its entry in the task index could not be \
             written ({err}). Nobody was woken, and {task_id} was not taken, so the next \
             assignment may use it. The assignment event already in the session log names \
             an assignment that was not made. Free the index (`{}`) and assign it again.",
            index.display()
        );
        return Exit::General.into();
    }

    if assigner == crate::agents::team::OPERATOR {
        println!("Assigned {task_id} to {assignee} [{}].", priority.as_str());
    } else {
        println!(
            "Assigned {task_id} to {assignee} from {assigner} [{}].",
            priority.as_str()
        );
    }

    let cwd = std::env::current_dir().unwrap_or_default();
    let wake = crate::agents::schedule::Wake::TaskAssigned { by: assigner.to_string(), depth: 0 };
    let outcome = match not_armed_for(layout, assignee, &wake) {
        Some(state) => crate::agents::wake::Outcome::NotArmed { state },
        None => crate::agents::wake::on_task_assigned(layout, &cwd, &assignment, &record, index),
    };
    match outcome {
        crate::agents::wake::Outcome::Worked {
            session,
            completion,
            notification,
            durability,
        } => {
            println!(
                "`{assignee}` woke and worked it in session {session}: {}.",
                if completion.success {
                    "completed"
                } else {
                    "failed"
                }
            );
            match &notification {
                crate::agents::orchestration::Notification::ToOperator { command } => {
                    println!("  {command}");
                }
                _ if durability.undelivered.is_some() => {
                    eprintln!(
                        "  `{assigner}` was not told: {}.",
                        durability.undelivered.as_deref().unwrap_or_default()
                    );
                }
                crate::agents::orchestration::Notification::Synchronous(_) => {
                    println!("  `{assigner}` was told: it is working, so the result is waiting.");
                }
                crate::agents::orchestration::Notification::Queued(_) => {
                    println!("  `{assigner}` is dormant. The result is queued for its next wake.");
                }
            }
            match durability.what_holds_it(&assignment.task_id, &session) {
                Some(said) => {
                    eprintln!("  {said}");
                    Exit::General.into()
                }
                None => Exit::Success.into(),
            }
        }
        crate::agents::wake::Outcome::Woke { session } => {
            eprintln!("`{assignee}` woke in session {session} but worked no task.");
            Exit::General.into()
        }
        crate::agents::wake::Outcome::Unworked { session, reason } => {
            eprintln!("`{assignee}` woke in session {session} and could not work it: {reason}");
            eprintln!(
                "  {} Fix the model first.",
                worked_again_by_hand(&task_id, assignee)
            );
            Exit::General.into()
        }
        crate::agents::wake::Outcome::OverBudget { message } => {
            eprintln!("`{assignee}` was not woken: {message}");
            eprintln!(
                "  {} Raise the limit for this period first with \
                 `resolute agent budget override {assignee} --amount <usd>`, or see \
                 `resolute agent budget {assignee}`.",
                worked_again_by_hand(&task_id, assignee)
            );
            Exit::BudgetExceeded.into()
        }
        crate::agents::wake::Outcome::Refused { why } => {
            eprintln!("`{assignee}` was not woken: {why}");
            let held = crate::agents::waiting::waiting_for(layout, assignee).is_ok_and(|held| held.waiting.iter().any(|wake| matches!(&wake.replay, crate::agents::waiting::Replay::Task { task_id: held_id } if held_id == &task_id)));
            if !held {
                eprintln!(
                    "  {} Do it once `resolute agent status {assignee}` shows the agent free.",
                    worked_again_by_hand(&task_id, assignee)
                );
            }
            Exit::General.into()
        }
        crate::agents::wake::Outcome::NotArmed { state } => {
            println!(
                "`{assignee}` is {} and was not woken, so the task is outstanding.",
                state.as_str()
            );
            match state {
                crate::agents::lifecycle::State::Registered => println!(
                    "  Arm it with `resolute agent activate {assignee}` first. {}",
                    worked_again_by_hand(&task_id, assignee)
                ),
                crate::agents::lifecycle::State::Paused => println!(
                    "  Pause means pause: resume it with `resolute agent resume {assignee}` \
                     first. {}",
                    worked_again_by_hand(&task_id, assignee)
                ),
                _ => println!("  See `resolute agent status {assignee}`."),
            }
            Exit::Success.into()
        }
        crate::agents::wake::Outcome::NoManifest { detail } => {
            eprintln!("`{assignee}` was not woken: {detail}");
            eprintln!("  The task is assigned and outstanding - `resolute task show {task_id}`.");
            Exit::General.into()
        }
    }
}

fn event_settings(held: Option<&crate::config::Config>) -> (Policy, usize) {
    let policy = Policy::from_config(held.and_then(|c| c.get("file_permissions")).and_then(|e| e.node.as_str()))
        .unwrap_or_default();
    let threshold = held
        .map(crate::events::log::threshold_from_config)
        .unwrap_or(crate::events::log::DEFAULT_INLINE_THRESHOLD_BYTES);
    (policy, threshold)
}

fn write_completion_event(
    layout: &Layout,
    held: &Option<crate::config::Config>,
    record: &crate::agents::tasks::TaskRecord,
    completion: &crate::agents::team::TaskCompletion,
    completed_ts: &str,
) -> Result<String, String> {
    use serde_json::{Map, Value};

    let _ = crate::storage::tree::ensure(layout);
    let cwd = std::env::current_dir().unwrap_or_default();
    let (policy, threshold) = event_settings(held.as_ref());
    let mut session = crate::session::live::LiveSession::start(
        layout,
        policy,
        threshold,
        &cwd.display().to_string(),
        "unconfigured",
        Map::new(),
        None,
        None,
        None,
        held.as_ref(),
    )
    .map_err(|err| format!("cannot open a session for the cancellation: {err}"))?;
    session
        .transition(
            crate::session::state::State::Running,
            crate::session::state::Reason::OperatorInitiated,
        )
        .map_err(|err| format!("cannot open a session for the cancellation: {err}"))?;

    let mut payload = Map::new();
    payload.insert("task_id".into(), Value::from(completion.task_id.clone()));
    payload.insert("assignee".into(), Value::from(record.assignee.clone()));
    payload.insert("assigner".into(), Value::from(record.assigner.clone()));
    payload.insert("result".into(), Value::from(completion.result.clone()));
    payload.insert("success".into(), Value::from(completion.success));

    debug_assert_eq!("task_completed", crate::agents::team::TASK_COMPLETED_EVENT);
    session
        .record_at(
            completed_ts.to_string(),
            crate::agents::team::TASK_COMPLETED_EVENT,
            payload,
        )
        .map_err(|err| format!("cannot write task_completed: {err}"))?;

    let id = session.id().to_string();
    session
        .end(
            crate::session::state::State::Completed,
            crate::session::state::Reason::TaskComplete,
        )
        .map_err(|err| {
            format!("task_completed was written in session {id}, and that session could not be closed: {err}")
        })?;
    Ok(id)
}

fn write_assignment_event(
    layout: &Layout,
    held: &Option<crate::config::Config>,
    assignment: &crate::agents::team::TaskAssignment,
    record: &crate::agents::tasks::TaskRecord,
) -> Result<String, String> {
    use serde_json::{Map, Value};

    let _ = crate::storage::tree::ensure(layout);
    let cwd = std::env::current_dir().unwrap_or_default();
    let (policy, threshold) = event_settings(held.as_ref());
    let mut session = crate::session::live::LiveSession::start(
        layout,
        policy,
        threshold,
        &cwd.display().to_string(),
        "unconfigured",
        Map::new(),
        Some(assignment.assigner.as_str()).filter(|name| *name != crate::agents::team::OPERATOR),
        None,
        None,
        held.as_ref(),
    )
    .map_err(|err| format!("cannot open a session for the assignment: {err}"))?;
    session
        .transition(
            crate::session::state::State::Running,
            crate::session::state::Reason::OperatorInitiated,
        )
        .map_err(|err| format!("cannot open a session for the assignment: {err}"))?;

    let mut payload = Map::new();
    payload.insert("task_id".into(), Value::from(assignment.task_id.clone()));
    payload.insert("assigner".into(), Value::from(assignment.assigner.clone()));
    payload.insert("assignee".into(), Value::from(assignment.assignee.clone()));
    payload.insert(
        "description".into(),
        Value::from(assignment.description.clone()),
    );
    payload.insert("priority".into(), Value::from(record.priority.as_str()));
    if let Some(deadline) = &assignment.deadline {
        payload.insert("deadline".into(), Value::from(deadline.clone()));
    }
    if let Some(team) = &record.team {
        payload.insert("team".into(), Value::from(team.clone()));
    }

    debug_assert_eq!("task_assigned", crate::agents::team::TASK_ASSIGNED_EVENT);
    session
        .record_at(
            record.assigned_ts.clone(),
            crate::agents::team::TASK_ASSIGNED_EVENT,
            payload,
        )
        .map_err(|err| format!("cannot write task_assigned: {err}"))?;

    let id = session.id().to_string();
    session
        .end(
            crate::session::state::State::Completed,
            crate::session::state::Reason::TaskComplete,
        )
        .map_err(|err| {
            format!("task_assigned was written in session {id}, and that session could not be closed: {err}")
        })?;
    Ok(id)
}

fn update_blockers(layout: &Layout, agent: &str) -> (Vec<String>, Vec<String>) {
    turns_still_working(layout, Some(agent))
}

pub fn turns_still_working(layout: &Layout, agent: Option<&str>) -> (Vec<String>, Vec<String>) {
    let mut working = Vec::new();
    let mut unread = Vec::new();
    let ids = match crate::cli::sessions_cmd::try_session_ids(layout) {
        Ok(ids) => ids,
        Err(why) => return (working, vec![format!("The session inventory at {} cannot be read: {why}", layout.sessions().display())]),
    };
    for id in ids {
        let reading = match crate::session::reading::of_session(layout, &id) {
            Ok(reading) => reading,
            Err(why) => { unread.push(format!("{id}: {why}")); continue; }
        };
        let owner = reading.events.first().and_then(|event| event.payload.get("agent")).and_then(serde_json::Value::as_str);
        if let Some(agent) = agent && owner.is_some_and(|owner| owner != agent) { continue; }
        match crate::cli::sessions_cmd::row_from(layout, id.clone(), &reading) {
            crate::cli::sessions_cmd::Scanned::Unread(why) => unread.push(why),
            crate::cli::sessions_cmd::Scanned::Row(row) => {
                if agent.is_some_and(|agent| row.agent.as_deref() != Some(agent)) || row.state.is_terminal() { continue; }
                if let Some(why) = row.not_whole { unread.push(format!("{id}: {why}")); continue; }
                let marker = reading.events.iter().rposition(|event| event.event_type == "session_state_change" && event.payload.get("turn_in_progress").and_then(serde_json::Value::as_bool).is_some());
                let in_turn = marker.and_then(|at| {
                    let working = reading.events[at].payload.get("turn_in_progress").and_then(serde_json::Value::as_bool)?;
                    if !working && reading.events[at + 1..].iter().any(|event| event.event_type == "session_state_change" && event.payload.get("to_state").and_then(serde_json::Value::as_str) == Some("running")) { None } else { Some(working) }
                });
                let pending_tool = reading.events.iter().any(|event| event.event_type == "tool_call" && crate::events::result_of(&reading.events, event).is_none());
                let busy = pending_tool || in_turn.unwrap_or(!matches!(row.state, crate::session::state::State::WaitingUserInput | crate::session::state::State::Detached));
                if busy { working.push(id); }
            }
            crate::cli::sessions_cmd::Scanned::Nothing => {}
        }
    }
    (working, unread)
}

fn set_aside_own_folder(layout: &Layout, name: &str) -> Result<Option<std::path::PathBuf>, String> {
    let folder = crate::agents::identity::own_folder(layout, name);
    if std::fs::symlink_metadata(&folder).is_err() {
        return Ok(None);
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|elapsed| elapsed.as_secs()).unwrap_or_default();
    let aside = layout.root().join(SET_ASIDE_FOLDERS).join(format!("{name}-{stamp}"));
    if let Some(parent) = aside.parent() {
        std::fs::create_dir_all(parent).map_err(|err| format!("{}: {err}", parent.display()))?;
    }
    std::fs::rename(&folder, &aside).map_err(|err| format!("{}: {err}", folder.display()))?;
    Ok(Some(aside))
}

fn delete_set_aside(aside: &std::path::Path) -> Result<(), String> {
    let Ok(metadata) = std::fs::symlink_metadata(aside) else { return Ok(()) };
    let gone = if metadata.is_dir() { std::fs::remove_dir_all(aside) } else { std::fs::remove_file(aside) };
    gone.map_err(|err| format!("{}: {err}", aside.display()))
}

enum FolderWent {
    Deleted(std::path::PathBuf),
    SetAside(std::path::PathBuf),
    Missing(std::path::PathBuf),
    Nowhere,
}

fn own_folder_taken_away(layout: &Layout, name: &str, remove_folder: bool) -> Result<FolderWent, String> {
    match (set_aside_own_folder(layout, name)?, remove_folder) {
        (Some(aside), true) => {
            delete_set_aside(&aside)?;
            Ok(FolderWent::Deleted(crate::agents::identity::own_folder(layout, name)))
        }
        (Some(aside), false) => Ok(FolderWent::SetAside(aside)),
        (None, _) => Ok(FolderWent::Nowhere),
    }
}

fn say_where_the_folder_went(layout: &Layout, name: &str, folder: &FolderWent) {
    match folder {
        FolderWent::Deleted(removed) => println!("  The folder it worked in ({}) was deleted, as --remove-folder asked.", removed.display()),
        FolderWent::SetAside(aside) => {
            println!("  The folder it worked in is kept at {}, so an agent installed under `{name}` again starts with an empty one.", aside.display());
            let older = older_set_aside(layout, name, aside);
            if !older.is_empty() {
                println!("  Older folders set aside for `{name}` are kept too: {}. Delete them by hand when they are no longer wanted, or uninstall with --remove-folder to delete the folder instead of setting it aside.", older.iter().map(|path| path.display().to_string()).collect::<Vec<_>>().join(", "));
            }
        }
        FolderWent::Missing(path) => println!("  The recorded working folder at {} is no longer present; no preserved copy is reported.", path.display()),
        FolderWent::Nowhere => {}
    }
}

const SET_ASIDE_FOLDERS: &str = "uninstalled-agent-folders";

pub(crate) fn is_set_aside_of(name: &str, entry: &str) -> bool {
    entry.rsplit_once('-').is_some_and(|(owner, stamp)| owner == name && !stamp.is_empty() && stamp.bytes().all(|byte| byte.is_ascii_digit()))
}

fn older_set_aside(layout: &Layout, name: &str, newest: &std::path::Path) -> Vec<std::path::PathBuf> {
    let parent = layout.root().join(SET_ASIDE_FOLDERS);
    let Ok(entries) = std::fs::read_dir(&parent) else { return Vec::new() };
    let mut older: Vec<std::path::PathBuf> = entries
        .flatten()
        .filter(|entry| entry.path() != newest && entry.file_name().to_str().is_some_and(|entry| is_set_aside_of(name, entry)))
        .map(|entry| entry.path())
        .collect();
    older.sort();
    older
}

pub fn hold_agent_for_reinstall(layout: &Layout, name: &str) -> Result<Option<crate::storage::lock::Guard>, String> {
    let Some(dir) = crate::agents::identity::install_dir(layout, name) else { return Ok(None) };
    if !dir.exists() {
        return Ok(None);
    }
    let guard = crate::agents::index::update_lock(layout, name)?;
    let (running, unread) = sessions_still_running(layout, name);
    if let Some(not_counted) = crate::cli::sessions_cmd::not_counted(&unread) {
        return Err(format!(
            "`{name}` was not reinstalled: {not_counted} One of them may be running `{name}`, and a session whose folder is replaced under it reads a manifest and files that changed mid-turn. Fix the log, or end that session first."
        ));
    }
    if !running.is_empty() {
        return Err(format!(
            "`{name}` was not reinstalled: {} session(s) of it still running ({}), and a session whose folder is replaced under it reads a manifest and files that changed mid-turn. Run the install again once they have ended, or stop one now with `resolute kill <id>`.",
            running.len(),
            running.join(", ")
        ));
    }
    Ok(Some(guard))
}

fn sessions_still_running(layout: &Layout, agent: &str) -> (Vec<String>, Vec<String>) {
    let (rows, unread) = crate::cli::sessions_cmd::scan_and_unread(layout);
    let running = rows
        .into_iter()
        .filter(|row| row.agent.as_deref() == Some(agent))
        .filter(|row| !row.state.is_terminal() && row.state != crate::session::state::State::Detached)
        .map(|row| row.id)
        .collect();
    (running, unread)
}

fn still_working(layout: &Layout, agent: &str, project: Option<&str>, because: &str) -> Option<String> {
    let (rows, _) = crate::cli::sessions_cmd::scan_and_unread(layout);
    let same = |held: &str, wanted: &str| {
        let canonical = |path: &str| std::fs::canonicalize(path).unwrap_or_else(|_| std::path::PathBuf::from(path));
        held == wanted || canonical(held) == canonical(wanted)
    };
    let running: Vec<String> = rows
        .into_iter()
        .filter(|row| row.agent.as_deref() == Some(agent))
        .filter(|row| !row.state.is_terminal() && row.state != crate::session::state::State::Detached)
        .filter(|row| project.is_none_or(|wanted| same(&row.project, wanted)))
        .map(|row| row.id)
        .collect();
    if running.is_empty() {
        return None;
    }
    Some(format!(
        "{} session(s) of `{agent}`{} still running ({}) and keep working until they end: {because}. \
         `resolute kill <id>` stops one now.",
        running.len(),
        project.map(|path| format!(" in `{path}`")).unwrap_or_default(),
        running.join(", ")
    ))
}

fn stop_the_agents_sessions(layout: &Layout, agent: &str) -> String {
    let (rows, _) = crate::cli::sessions_cmd::scan_and_unread(layout);
    let open: Vec<String> = rows
        .into_iter()
        .filter(|row| row.agent.as_deref() == Some(agent) && !row.state.is_terminal())
        .map(|row| row.id)
        .collect();
    if open.is_empty() {
        return format!("No session of `{agent}` was open.");
    }
    let client = match crate::cli::client::Client::connect_if_running(&layout.socket()) {
        Ok(Some(client)) => client,
        Ok(None) => {
            return format!(
                "{} session(s) of `{agent}` are recorded as open ({}), and no daemon is running to kill them. One \
                 running in its own terminal ends before its next model turn; `resolute kill <id>` settles a record \
                 left open.",
                open.len(),
                open.join(", ")
            );
        }
        Err(why) => {
            return format!(
                "{} session(s) of `{agent}` ({}) could not be stopped: {why} `resolute kill <id>` stops each once the \
                 daemon answers.",
                open.len(),
                open.join(", ")
            );
        }
    };
    let mut killed = Vec::new();
    let mut not_killed = Vec::new();
    for id in open {
        let asked = client.request(
            &crate::daemon::protocol::ClientMessage::Kill {
                session_id: id.clone(),
                force: false,
                reason: Some(format!("the agent `{agent}` was terminated")),
            },
            |frame| match frame {
                crate::daemon::protocol::ServerMessage::Reply { .. } => Some(Ok(())),
                crate::daemon::protocol::ServerMessage::Error { message } => Some(Err(message.clone())),
                _ => None,
            },
        );
        match asked {
            Ok(()) => killed.push(id),
            Err(why) => not_killed.push(format!("{id} ({why})")),
        }
    }
    match (killed.is_empty(), not_killed.is_empty()) {
        (_, true) => format!("Killed {} session(s) of `{agent}`: {}.", killed.len(), killed.join(", ")),
        (true, false) => format!("No session of `{agent}` could be killed: {}. `resolute kill <id>` tries one again.", not_killed.join("; ")),
        (false, false) => format!(
            "Killed {} session(s) of `{agent}` ({}); these were not: {}. `resolute kill <id>` tries one again.",
            killed.len(),
            killed.join(", "),
            not_killed.join("; ")
        ),
    }
}

fn recorded_running(layout: &Layout, agent: &str) -> String {
    let (rows, unread) = crate::cli::sessions_cmd::scan_and_unread(layout);
    let running = rows
        .into_iter()
        .filter(|row| row.agent.as_deref() == Some(agent))
        .filter(|row| !row.state.is_terminal() && row.state != crate::session::state::State::Detached)
        .count();
    let said = format!(
        "{running} recorded as running in their logs"
    );
    match crate::cli::sessions_cmd::not_counted(&unread) {
        Some(not_counted) => format!("{said}; {not_counted}"),
        None => said,
    }
}

fn open_sessions_said(layout: &Layout, agent: &str) -> String {
    let client = match crate::cli::client::Client::connect(&layout.socket()) {
        Ok(client) => client,
        Err(why) => return format!("cannot be told - {why}"),
    };
    let asked = client.request(
        &crate::daemon::protocol::ClientMessage::AgentSessions {
            agent: agent.to_string(),
        },
        |frame| match frame {
            crate::daemon::protocol::ServerMessage::Reply { data } => {
                Some(Ok(data.get("open").and_then(serde_json::Value::as_u64)))
            }
            crate::daemon::protocol::ServerMessage::Error { message } => Some(Err(message.clone())),
            _ => None,
        },
    );
    match asked {
        Ok(Some(open)) => open.to_string(),
        Ok(None) => "cannot be told - the daemon named no count".to_string(),
        Err(why) => format!("cannot be told - {why}"),
    }
}

fn unread_index_exit(err: &std::io::Error) -> Exit {
    match err.kind() {
        std::io::ErrorKind::PermissionDenied => Exit::PermissionDenied,
        std::io::ErrorKind::InvalidData => Exit::CleanupNeeded,
        _ => Exit::General,
    }
}

fn not_armed_for(
    layout: &Layout,
    agent: &str,
    wake: &crate::agents::schedule::Wake,
) -> Option<crate::agents::lifecycle::State> {
    let row = crate::agents::index::row_of(layout, agent).ok()?;
    matches!(
        crate::agents::scheduler::disposition(row.state, wake),
        crate::agents::scheduler::Disposition::Drop
    )
    .then_some(row.state)
}

fn worked_again_by_hand(task_id: &str, assignee: &str) -> String {
    format!(
        "Task {task_id} stays assigned and nothing works it again on its own: cancel it with \
         `resolute task cancel {task_id}` and assign it again with \
         `resolute task assign {assignee} <description>`."
    )
}

fn unread_index_message(index: &std::path::Path, err: &dyn std::fmt::Display) -> String {
    format!(
        "error: {err}\n  The index at {} could not be read, so this command has not seen \
         the tasks and is not reporting that there are none. Nothing has been lost: every \
         task is in the session log it was assigned in, and `resolute doctor --fix` \
         rebuilds the index from those logs once the index can be read and written.",
        index.display()
    )
}

fn held_tasks(index: &std::path::Path) -> Result<crate::agents::tasks::Reading, (String, Exit)> {
    crate::agents::tasks::read_for_query(index)
        .map_err(|err| (unread_index_message(index, &err), unread_index_exit(&err)))
}

fn partial_index_notice(
    index: &std::path::Path,
    reading: &crate::agents::tasks::Reading,
    listed: bool,
) {
    if reading.every_line_read() {
        return;
    }
    let scope = match listed {
        true => "so what is above came from the part that read, not from every task it holds",
        false => "so the tasks it holds have not all been seen",
    };
    eprintln!(
        "warning: {} could not be read whole, {scope}:",
        index.display()
    );
    for unread in &reading.unread {
        eprintln!("  ! {unread}");
    }
    eprintln!(
        "  Repair or remove the line named, then run `resolute doctor --fix` to rebuild \
         the index from the session logs. Removing it discards what only the index held \
         for that task: the session it was worked in, and any completion its own log \
         never received. The other lines are unaffected."
    );
}

fn active_tasks(index: &std::path::Path, agent: &str, now: &str) -> Result<u32, (String, Exit)> {
    let held = crate::agents::tasks::try_load(index)
        .map_err(|err| (unread_index_message(index, &err), unread_index_exit(&err)))?;
    Ok(held
        .into_iter()
        .filter(|record| record.assignee == agent)
        .filter(|record| matches!(record.state(now), TaskState::Assigned | TaskState::Expired))
        .count() as u32)
}

fn task_index(layout: &Layout) -> Result<std::path::PathBuf, (String, Exit)> {
    let index = layout.tasks().join(crate::agents::tasks::INDEX_FILE);
    if index.exists() {
        return Ok(index);
    }
    let events = task_events(layout)?;
    if events.is_empty() {
        return Ok(index);
    }
    rebuild_from(layout, &index, &events)?;
    Ok(index)
}

fn team_resolver(layout: &Layout) -> impl Fn(&str) -> Option<String> {
    let teams: Vec<crate::agents::team::Team> = installed_teams(layout)
        .teams
        .into_iter()
        .map(|(_, package)| package.team)
        .collect();
    move |assignee: &str| crate::agents::orchestration::assignee_team(&teams, assignee)
}

pub(crate) fn rebuild_the_task_index(layout: &Layout) -> Result<usize, String> {
    let index = layout.tasks().join(crate::agents::tasks::INDEX_FILE);
    let events = task_events(layout).map_err(|(why, _)| why)?;
    rebuild_from(layout, &index, &events).map_err(|(why, _)| why)
}

fn rebuild_from(
    layout: &Layout,
    index: &std::path::Path,
    events: &[crate::events::Event],
) -> Result<usize, (String, Exit)> {
    crate::agents::tasks::rebuild(index, events, team_resolver(layout), Policy::configured_for_operator()).map_err(
        |err| {
            (
                format!("The task index was not rebuilt: {err}"),
                unread_index_exit(&err),
            )
        },
    )
}

pub(crate) fn task_index_beside_the_logs(
    layout: &Layout,
) -> Result<
    (
        Vec<crate::agents::tasks::TaskRecord>,
        Vec<crate::agents::tasks::TaskRecord>,
    ),
    String,
> {
    let index = layout.tasks().join(crate::agents::tasks::INDEX_FILE);
    let events = task_events_with_mode(layout, false).map_err(|(why, _)| why)?;
    let held = crate::agents::tasks::try_load(&index).map_err(|err| err.to_string())?;
    let derived = crate::agents::tasks::derived(&events, team_resolver(layout), &held);
    Ok((held, derived))
}

fn task_log_warning(layout: &Layout, path: &std::path::Path, id: &str, detail: &str) {
    let message = format!("warning: The log for session {id} at {} could not be read {detail}. Only readable session events were used; a task held only by unreadable data may be absent. Repair the log, then run `resolute doctor --fix`.", path.display());
    eprintln!("{message}");
    crate::daemon::log::note(layout, &message);
}

fn task_events(layout: &Layout) -> Result<Vec<crate::events::Event>, (String, Exit)> {
    task_events_with_mode(layout, true)
}

fn task_events_with_mode(layout: &Layout, skip_unreadable: bool) -> Result<Vec<crate::events::Event>, (String, Exit)> {
    let mut found: Vec<crate::events::Event> = Vec::new();
    let ids = crate::cli::sessions_cmd::try_session_ids(layout).map_err(|err| {
        (
            format!(
                "The sessions in {} could not be listed: {err}. The task index is built \
                 from every session's log, so a listing that stops part way leaves the \
                 tasks in the rest out of it. Check the directory is readable, then run \
                 the command again.",
                layout.sessions().display()
            ),
            unread_index_exit(&err),
        )
    })?;
    for id in ids {
        let path = layout.session_events(&id);
        let body = match std::fs::read_to_string(&path) {
            Ok(body) => body,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(err) if !skip_unreadable => {
                return Err((format!("The log for session {id} could not be read: {err}. Repair or remove {}, then run the command again.", path.display()), unread_index_exit(&err)));
            }
            Err(err) => {
                task_log_warning(layout, &path, &id, &format!("because {err}"));
                continue;
            }
        };
        let whole = body.ends_with('\n');
        let lines: Vec<&str> = body.lines().collect();
        let last = lines.len().saturating_sub(1);
        let mut events = Vec::new();
        for (at, line) in lines.iter().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            match crate::events::Event::from_json(line) {
                Ok(event) => events.push(event),
                Err(_) if !skip_unreadable && at == last && !whole => {}
                Err(err) if !skip_unreadable => {
                    return Err((format!("The log for session {id} does not read as events at line {}: {err}. Repair or remove {}, then run the command again.", at + 1, path.display()), Exit::General));
                }
                Err(err) => task_log_warning(layout, &path, &id, &format!("at line {}: {err}", at + 1)),
            }
        }
        found.extend(events.into_iter().filter(|event| {
            event.event_type == crate::agents::team::TASK_ASSIGNED_EVENT
                || event.event_type == crate::agents::team::TASK_COMPLETED_EVENT
        }));
    }
    found.sort_by(|a, b| (&a.ts, &a.session, a.seq).cmp(&(&b.ts, &b.session, b.seq)));
    Ok(found)
}

fn sweep_expired(index: &std::path::Path, now: &str) {
    let Err(err) = crate::agents::tasks::sweep_expired(index, now, Policy::configured_for_operator()) else {
        return;
    };
    if crate::agents::tasks::try_load(index)
        .err()
        .is_some_and(|read| read.to_string() == err.to_string())
    {
        return;
    }
    eprintln!(
        "resolute: {err}\n  A task past its deadline is still treated as expired, \
         because that is read from the deadline rather than from the mark."
    );
}

fn expiry_note(records: &[crate::agents::tasks::TaskRecord], now: &str) {
    if records
        .iter()
        .any(|record| record.state(now) == TaskState::Expired)
    {
        println!("\n{}", crate::agents::team::EXPIRY_DOES_NOT_KILL);
    }
}

fn state_word(state: TaskState) -> &'static str {
    match state {
        TaskState::Assigned => "assigned",
        TaskState::Completed => "reported completed",
        TaskState::Failed => "reported failed",
        TaskState::Expired => "expired",
    }
}

fn since_epoch(raw: &str, now: i64) -> Result<i64, String> {
    let said = raw.trim();
    if let Some(span) = crate::reporting::metric::parse_duration(said) {
        return Ok(now.saturating_sub(span as i64));
    }
    match crate::agents::tasks::parse_deadline(said) {
        Ok(end_of_day) if said.len() == 10 => Ok(end_of_day - 86_399),
        Ok(at) => Ok(at),
        Err(_) => Err(format!(
            "`{said}` is not a time `--since` reads, so no task was listed against it. Give a \
             span back from now (`30m`, `12h`, `7d`, `2w`), a date written YYYY-MM-DD (from the \
             start of that day, UTC), or a date and time written YYYY-MM-DDTHH:MM (UTC unless it \
             ends in an offset such as +02:00)."
        )),
    }
}

fn flag_value<'a>(args: &'a [&'a str], flag: &str) -> Option<&'a str> {
    args.iter()
        .position(|arg| *arg == flag)
        .and_then(|at| args.get(at + 1).copied())
        .filter(|value| !value.starts_with("--"))
}

pub fn project(args: &[&str], home: std::path::PathBuf) -> ExitCode {
    let cwd = std::env::current_dir().unwrap_or_default();
    let json = args.contains(&"--json");
    let args: Vec<&str> = args.iter().copied().filter(|arg| *arg != "--json").collect();

    match args.as_slice() {
        ["show", path] => project_show(&home, std::path::Path::new(path), json),
        [] | ["show"] => project_show(&home, &cwd, json),
        ["list"] => project_list(&home, json, false),
        ["list", "--notes-read"] => project_list(&home, json, true),
        ["remove", "--id", id] => project_dropped_by_id(&home, id, json),
        [verb @ ("close" | "reopen" | "remove"), path] => project_lifecycle(&home, &cwd, verb, path, json),
        ["accept", id, rest @ ..] => project_accept(&home, &cwd, id, rest, json),
        ["reset-seq", path] => project_reset_seq(&home, &cwd, path, json),
        ["move", _, _] => project_move(),
        ["share", path] => project_share(&home, &cwd, path, crate::projects::repo::History::LeftHome, json),
        ["share", path, "--with-history"] => project_share(&home, &cwd, path, crate::projects::repo::History::Taken, json),
        ["delete", path, rest @ ..] => {
            let typed = match rest {
                [] => None,
                ["--name", typed] => Some(typed.to_string()),
                _ => {
                    eprintln!("usage: resolute project delete <path> [--name <the project's name>]");
                    return Exit::General.into();
                }
            };
            project_delete(&home, &cwd, path, typed, json)
        }
        _ => {
            if let Some(said) = crate::cli::help_cmd::not_a_command("project", &args) {
                eprintln!("{said}");
            }
            eprintln!("usage: resolute project list [--notes-read] | show [path] | close <path> | reopen <path> | remove <path> | remove --id <id> | accept <id> --folder <path> --identity <token> | move <old> <new> | delete <path> [--name <name>] | share <path> [--with-history] | reset-seq <path>");
            Exit::General.into()
        }
    }
}

fn the_folder_named(cwd: &std::path::Path, raw: &str) -> Result<std::path::PathBuf, String> {
    let given = std::path::Path::new(raw);
    let absolute = if given.is_absolute() || raw.starts_with('~') { given.to_path_buf() } else { cwd.join(given) };
    crate::projects::project_folder(&absolute.display().to_string())
}

fn the_operators_socket(home: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let configured = crate::cli::display_redaction::display_configuration()
        .map_err(|why| format!("The configuration cannot be read ({why}), so the daemon's socket (`daemon.socket_path`) is not known and nothing was asked of it or changed. The operator fixes the configuration (`resolute config check` names what is wrong), then acts again."))?;
    Ok(Layout::at(home).as_configured(Some(&configured)).socket())
}

fn asked_of_the_daemon(home: &std::path::Path, message: &crate::daemon::protocol::ClientMessage) -> Result<Option<serde_json::Value>, String> {
    use crate::daemon::protocol::ServerMessage;
    let Some(client) = crate::cli::client::Client::connect_if_running(&the_operators_socket(home)?)? else {
        return Ok(None);
    };
    client
        .request(message, |frame| match frame {
            ServerMessage::Reply { data } => Some(Ok(data.clone())),
            ServerMessage::Error { message } => Some(Err(message.clone())),
            _ => None,
        })
        .map(Some)
}

fn the_sessions_the_daemon_runs(home: &std::path::Path) -> Result<Vec<serde_json::Value>, String> {
    let rows = match asked_of_the_daemon(home, &crate::daemon::protocol::ClientMessage::List { all: false }) {
        Ok(None) => return Ok(Vec::new()),
        Ok(Some(data)) => data["sessions"].as_array().cloned().ok_or_else(|| format!("its reply named no sessions: {data}")),
        Err(why) => Err(why),
    };
    rows.map_err(|why| format!("The daemon's sessions could not be listed ({why}), so whether one is open in or around the folder is not known, and nothing was accepted. The operator checks `resolute daemon status`, then acts again."))
}

fn sessions_at_or_around(rows: &[serde_json::Value], folder: &std::path::Path) -> Vec<String> {
    rows.iter()
        .filter(|row| row["state"].as_str().and_then(crate::session::state::State::parse).is_none_or(|state| !state.is_terminal()))
        .filter(|row| row["project"].as_str().is_some_and(|project| !project.is_empty() && crate::projects::identity::a_folder_at_or_around(folder, std::path::Path::new(project))))
        .map(|row| row["session_id"].as_str().map_or_else(|| format!("a session the daemon names without an id: {row}"), str::to_string))
        .collect()
}

fn refused_in_a_tool_tree(said: &str) -> Option<ExitCode> {
    let tool_owner = std::env::var_os(crate::sandbox::kill::PROCESS_OWNER);
    let in_a_tool_tree = if tool_owner.is_some_and(|owner| !owner.is_empty()) { Ok(true) } else { crate::sandbox::kill::inside_a_tool_tree() };
    match in_a_tool_tree {
        Ok(false) => None,
        Ok(true) => {
            eprintln!("{said}");
            Some(Exit::General.into())
        }
        Err(why) => {
            eprintln!("{why} Nothing was asked and nothing was changed.");
            Some(Exit::General.into())
        }
    }
}

fn project_dropped_by_id(home: &std::path::Path, raw: &str, json: bool) -> ExitCode {
    if let Some(refused) = refused_in_a_tool_tree(crate::projects::identity::REMOVE_BY_ID_RUN_BY_A_TOOL) {
        return refused;
    }
    let dropped = crate::projects::identity::ProjectId::id_named(raw)
        .map_err(|why| format!("`{raw}` is not a project id ({why}). Nothing was changed. `resolute project list` names the id of each entry whose folder is not its own."))
        .and_then(|id| {
            let folder = crate::projects::identity::droppable_by_id(home, &id)?;
            let password = crate::cli::secret::read_hidden_line_from_the_terminal(&format!(
                "Removing the project with the id {} from Resolute; it is listed at {}, where the folder now is not its own, and any copy held ready to share it is deleted. Type the user password only if you started this act\nUser password",
                id.id_text(),
                folder.display()
            ))?;
            crate::projects::identity::dropped_by_id(home, &id, &password).map(|(folder, share_deleted)| (id, folder, share_deleted))
        });
    match dropped {
        Ok((id, folder, share_deleted)) => {
            if json {
                println!("{}", serde_json::json!({"id": id.id_text(), "project_path": folder.display().to_string(), "removed": true, "share_deleted": share_deleted}));
            } else {
                println!("Removed the project with the id {} from Resolute; it was listed at {}, where the folder now is not its own. No project folder was changed.", id.id_text(), crate::cli::table::cell(folder.display()));
                if share_deleted {
                    println!("{}", crate::projects::A_REMOVED_PROJECTS_SHARE_IS_DELETED);
                }
            }
            Exit::Success.into()
        }
        Err(why) => {
            eprintln!("{why}");
            Exit::Config.into()
        }
    }
}

fn project_reset_seq(home: &std::path::Path, cwd: &std::path::Path, raw: &str, json: bool) -> ExitCode {
    if let Some(refused) = refused_in_a_tool_tree("`resolute project reset-seq` accepts that a project's board lost records, and this process is in a session's tool tree. Nothing was recorded. The operator runs it in their own terminal.") {
        return refused;
    }
    let done = the_folder_named(cwd, raw).and_then(|root| {
        let seal = crate::projects::Seal::of_data_root(home)?;
        crate::projects::record_the_loss_accepted(&root, &seal, crate::events::clock::epoch_from_iso8601(&crate::events::clock::now_iso8601()).unwrap_or_default()).map(|record| (root, record))
    });
    match done {
        Ok((root, record)) => {
            let said = match &record.action {
                crate::projects::Action::Note { text, .. } => text.clone(),
                _ => String::new(),
            };
            if json {
                println!("{}", serde_json::json!({"project_path": root.display().to_string(), "seq": record.seq, "note": said}));
            } else {
                println!("{} Recorded on the board of {} as record {}; new records follow it.", said, crate::cli::table::cell(root.display()), record.seq);
            }
            Exit::Success.into()
        }
        Err(why) => {
            eprintln!("{why}");
            Exit::General.into()
        }
    }
}

fn project_lifecycle(home: &std::path::Path, cwd: &std::path::Path, verb: &str, raw: &str, json: bool) -> ExitCode {
    use crate::daemon::protocol::ClientMessage;
    let done = the_folder_named(cwd, raw).and_then(|root| {
        let project_path = root.display().to_string();
        let message = match verb {
            "close" => ClientMessage::ProjectClose { project_path },
            "reopen" => ClientMessage::ProjectReopen { project_path },
            _ => ClientMessage::ProjectRemove { project_path },
        };
        match asked_of_the_daemon(home, &message)? {
            Some(data) => Ok((root, data)),
            None => {
                let on_disk = |folder: &std::path::Path| crate::projects::identity::sessions_on_disk_open_beneath(home, folder);
                let recorded_open = std::cell::Cell::new(false);
                let open = |folder: &std::path::Path| {
                    let open = on_disk(folder);
                    recorded_open.set(!open.is_empty());
                    open
                };
                let done = match verb {
                    "close" => crate::projects::close_project(home, &root, &open).map(|_| false),
                    "reopen" => crate::projects::reopen_project(home, &root).map(|()| false),
                    _ => crate::projects::remove_project(home, &root, &open),
                };
                let share_deleted = done.map_err(|why| match recorded_open.get() {
                    true => format!("{why} No daemon answers, so each is either running in a terminal (`resolute run`), or a record a crashed daemon or terminal left open: the operator starts the daemon with `resolute daemon start`, then runs `resolute kill <session>` for each, which ends a left-open record and names the process of one still running, to be stopped where it runs."),
                    false => why,
                })?;
                Ok((root.clone(), serde_json::json!({"project_path": root.display().to_string(), "share_deleted": share_deleted})))
            }
        }
    });
    match done {
        Ok((root, data)) => {
            if json {
                println!("{data}");
            } else {
                let at = crate::cli::table::cell(root.display());
                let as_typed = crate::daemon::credentials::as_a_shell_word(&root.display().to_string());
                match verb {
                    "close" => println!("Closed {at}. It is off the Projects page and the project list; its folder, board and history are kept. Until it is reopened it takes no new session, ask or board change. `resolute project reopen {as_typed}` brings it back."),
                    "reopen" => println!("Reopened {at}. It is on the Projects page and in the project list again."),
                    _ => {
                        println!("Removed {at} from Resolute. The folder and everything in it are as they were; a session run there does not list it again. Making it a project again from the Projects page brings it back.");
                        if data.get("share_deleted").and_then(serde_json::Value::as_bool) == Some(true) {
                            println!("{}", crate::projects::A_REMOVED_PROJECTS_SHARE_IS_DELETED);
                        }
                    }
                }
            }
            Exit::Success.into()
        }
        Err(why) => {
            eprintln!("{why}");
            Exit::General.into()
        }
    }
}

fn project_accept(home: &std::path::Path, cwd: &std::path::Path, raw_id: &str, rest: &[&str], json: bool) -> ExitCode {
    let usage = "usage: resolute project accept <id> --folder <path> --identity <token>   (the id, folder and identity are the ones `resolute project list` prints for a project it holds for the operator)";
    let (Some(folder), Some(token)) = (flag_value(rest, "--folder"), flag_value(rest, "--identity")) else {
        eprintln!("{usage}");
        return Exit::General.into();
    };
    if let Some(refused) = refused_in_a_tool_tree(crate::projects::identity::ACCEPT_RUN_BY_A_TOOL) {
        return refused;
    }
    if rest.len() != 4 {
        eprintln!("`resolute project accept` takes exactly the id, `--folder <path>` and `--identity <token>`, and this was given more. Nothing was changed. The operator copies the command `resolute project list` prints, with the folder quoted as it is there.\n{usage}");
        return Exit::General.into();
    }
    let done = crate::projects::identity::ProjectId::id_named(raw_id)
        .map_err(|why| format!("`{raw_id}` is not a project id ({why}). Nothing was changed. `resolute project list` names the id of each project it holds for the operator."))
        .and_then(|id| the_folder_named(cwd, folder).map(|root| (id, root)))
        .and_then(|(id, root)| {
            let on_disk = crate::projects::identity::sessions_open_on_disk(home);
            let live = std::cell::RefCell::new(the_sessions_the_daemon_runs(home)?);
            let open = |folder: &std::path::Path| {
                let mut open = on_disk(folder);
                open.extend(sessions_at_or_around(&live.borrow(), folder));
                open.sort();
                open.dedup();
                open
            };
            crate::projects::identity::acceptance_allowed(home, &id, token, &root, &open)?;
            let password = crate::cli::secret::read_hidden_line_from_the_terminal(&format!(
                "Accepting {} as the folder of the project with the id {} (identity {token}). Type the user password only if you started this act\nUser password",
                root.display(),
                id.id_text()
            ))?;
            *live.borrow_mut() = the_sessions_the_daemon_runs(home)?;
            crate::projects::identity::the_terminal_accepts_the_held_folder(home, &id, token, &root, &password, &open, crate::projects::lifecycle::ENTRIES_DRAIN_WITHIN)
        });
    match done {
        Ok(accepted) => {
            if json {
                println!("{}", serde_json::json!({"id": accepted.id.id_text(), "project_path": accepted.folder.display().to_string(), "accepted": true}));
            } else {
                println!("Accepted {} as the folder of the project with the id {}. It acts as that project again: its memory, history, permissions, share and status are its.", crate::cli::table::cell(accepted.folder.display()), accepted.id.id_text());
            }
            Exit::Success.into()
        }
        Err(why) => {
            eprintln!("{why}");
            Exit::Config.into()
        }
    }
}

fn project_move() -> ExitCode {
    eprintln!("{}", crate::projects::MOVING_A_PROJECT_IS_NOT_AVAILABLE_YET);
    Exit::General.into()
}

fn project_share(home: &std::path::Path, cwd: &std::path::Path, raw: &str, history: crate::projects::repo::History, json: bool) -> ExitCode {
    if let Some(refused) = refused_in_a_tool_tree(crate::projects::repo::SHARE_RUN_BY_A_TOOL) {
        return refused;
    }
    let done = the_folder_named(cwd, raw).and_then(|root| {
        if !crate::projects::is_a_project(home, &root) {
            return Err(format!("{} is not a project, so nothing was shared. Make it a project from the Projects page, then share it.", root.display()));
        }
        if history == crate::projects::repo::History::Taken
            && !json
            && let Some(bytes) = crate::projects::repo::history_kept(&root)
        {
            println!("Taking the earlier history of {} ({}); this stops after ten minutes if git is kept waiting.", crate::cli::table::cell(root.display()), crate::cli::doctor::size_words(bytes));
        }
        crate::projects::repo::share_project(home, &root, history).map(|shared| (root, shared))
    });
    match done {
        Ok((root, shared)) => {
            if json {
                println!("{}", serde_json::json!({"project_path": root.display().to_string(), "files": shared.files, "history_kept_bytes": shared.history_kept, "versions_taken": shared.history_taken, "unfinished_cleared": shared.cleared.as_ref().map(|left| left.display().to_string())}));
            } else {
                let at = crate::cli::table::cell(root.display());
                if let Some(left) = &shared.cleared {
                    println!("An earlier share of {at} did not finish; what it left in {} was removed first.", crate::cli::table::cell(left.display()));
                }
                match shared.history_taken {
                    0 => println!("{at} is held ready to share from its current state: {} files.", shared.files),
                    _ => println!("{at} is held ready to share with its history: {} files now.", shared.files),
                }
                let size = shared.history_kept.map(crate::cli::doctor::size_words).unwrap_or_default();
                if shared.history_taken > 0 {
                    println!("Its {} earlier versions ({size}) are shared with it, every file they ever held included.", shared.history_taken);
                } else if shared.history_kept.is_some() {
                    println!("Its earlier history ({size}) stays on this machine; only the current files are shared. `resolute project share {} --with-history` shares it too.", crate::daemon::credentials::as_a_shell_word(&root.display().to_string()));
                }
            }
            Exit::Success.into()
        }
        Err(why) => {
            eprintln!("{why}");
            Exit::General.into()
        }
    }
}

fn project_delete(home: &std::path::Path, cwd: &std::path::Path, raw: &str, typed: Option<String>, json: bool) -> ExitCode {
    use crate::daemon::protocol::ClientMessage;
    use std::io::{BufRead, IsTerminal, Write};
    let root = match the_folder_named(cwd, raw) {
        Ok(root) => root,
        Err(why) => {
            eprintln!("{why}");
            return Exit::General.into();
        }
    };
    let project_path = root.display().to_string();
    let plan = match asked_of_the_daemon(home, &ClientMessage::ProjectDeletePlan { project_path: project_path.clone() }) {
        Ok(Some(plan)) => Ok(plan),
        Ok(None) => Err(format!(
            "Nothing was deleted: no daemon answers, so the sessions open in {} cannot be checked. The operator starts it with `resolute daemon start`, then deletes again.",
            root.display()
        )),
        Err(why) => Err(why),
    };
    let plan = match plan {
        Ok(plan) => plan,
        Err(why) => {
            eprintln!("{why}");
            return Exit::General.into();
        }
    };
    let name = crate::projects::the_name_to_type(&root);
    eprintln!(
        "This deletes {} and everything in it: {} file(s), {} byte(s). It also removes the project from Resolute. Nothing of Resolute's own data is touched. It is refused while a session is open in the folder, beneath it, or in any folder that holds it; {} open now.",
        crate::cli::table::cell(root.display()),
        plan["files"],
        plan["bytes"],
        plan["sessions_open"].as_array().map_or(0, Vec::len)
    );
    let typed = match typed {
        Some(typed) => typed,
        None if std::io::stdin().is_terminal() => {
            eprint!("Type the project's name, `{name}`, to delete it: ");
            let _ = std::io::stderr().flush();
            let mut line = String::new();
            let _ = std::io::stdin().lock().read_line(&mut line);
            line.trim().to_string()
        }
        None => {
            eprintln!("Nothing was deleted: with no terminal to type it in, give the project's name with `--name {name}`.");
            return Exit::General.into();
        }
    };
    let token = plan["plan"].as_str().unwrap_or_default().to_string();
    let deleted = match asked_of_the_daemon(home, &ClientMessage::ProjectDelete { project_path, name: typed.clone(), plan: token }) {
        Ok(Some(data)) => Ok(data),
        Ok(None) => Err("Nothing was deleted: the daemon stopped answering before the delete, so the sessions open in the folder cannot be checked. The operator starts it with `resolute daemon start`, then deletes again.".to_string()),
        Err(why) => Err(why),
    };
    match deleted {
        Ok(data) => {
            if json {
                println!("{data}");
            } else {
                println!("Deleted {} and removed it from Resolute.", crate::cli::table::cell(root.display()));
            }
            Exit::Success.into()
        }
        Err(why) => {
            eprintln!("{why}");
            Exit::General.into()
        }
    }
}

struct Board {
    goals: usize,
    cards: usize,
    done: usize,
    open_questions: usize,
    unreadable: usize,
    missing: String,
}

impl Board {
    fn as_document(&self) -> serde_json::Value {
        serde_json::json!({
            "goals": self.goals,
            "cards": self.cards,
            "done": self.done,
            "open_questions": self.open_questions,
            "unreadable_lines": self.unreadable,
            "missing_records": (!self.missing.is_empty()).then_some(&self.missing),
        })
    }

    fn said_in_brief(&self) -> String {
        let mut said = format!(
            "{} goal(s), {} card(s) under them, {} done, {} open question(s)",
            self.goals, self.cards, self.done, self.open_questions
        );
        if self.unreadable > 0 {
            said.push_str(&format!(
                "; {} line(s) of its log are not read, because this daemon did not seal them",
                self.unreadable
            ));
        }
        if !self.missing.is_empty() {
            said.push_str(&format!(
                "; record number(s) {} are missing from its log, so it is partial and takes no new record until the operator restores the log or runs `resolute project reset-seq`",
                self.missing
            ));
        }
        said
    }
}

fn has_a_board(home: &std::path::Path, root: &std::path::Path) -> bool {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    !matches!(std::fs::symlink_metadata(crate::projects::log_file(&root)), Err(err) if err.kind() == std::io::ErrorKind::NotFound)
        || crate::projects::known_projects(home).contains(&root)
}

fn board_of(home: &std::path::Path, root: &std::path::Path) -> Result<Board, String> {
    let log = crate::projects::log_file(root);
    let read = match std::fs::symlink_metadata(&log) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => match crate::projects::Seal::if_kept(home) {
            Some(seal) => crate::projects::read_log(root, &seal)?,
            None => crate::projects::Read::nothing(),
        },
        Err(err) => return Err(format!("{} cannot be read, so this board is not shown as empty: {err}", log.display())),
        Ok(_) => crate::projects::read_log(root, &crate::projects::Seal::of_data_root(home)?)?,
    };
    let state = crate::projects::State::from_records(&read.records);
    let kept: Vec<&crate::projects::Card> = state.cards.iter().filter(|card| !card.dropped).collect();
    Ok(Board {
        goals: kept.iter().filter(|card| card.is_goal()).count(),
        cards: kept.iter().filter(|card| !card.is_goal()).count(),
        done: kept.iter().filter(|card| !card.is_goal() && card.all_passed()).count(),
        open_questions: state
            .notes
            .iter()
            .filter(|note| note.kind == crate::projects::NoteKind::Ask && !note.answered)
            .filter(|note| !note.card.as_deref().and_then(|id| state.find_card(id)).is_some_and(|card| card.dropped))
            .count(),
        unreadable: read.unreadable.len(),
        missing: read.missing_said(),
    })
}

fn project_list(home: &std::path::Path, json: bool, notes_read: bool) -> ExitCode {
    let mut faults = 0;
    let mut refused_with: Vec<String> = Vec::new();
    let notes = match crate::projects::identity::notes_from_giving_ids(home) {
        Ok(notes) => notes,
        Err(why) => {
            faults += 1;
            eprintln!("{why}");
            refused_with.push(why);
            Vec::new()
        }
    };
    let mut folders = match crate::projects::the_projects_listed(home) {
        Ok(folders) => folders,
        Err(why) => {
            faults += 1;
            eprintln!("{why}");
            Vec::new()
        }
    };
    notes.iter().for_each(|note| eprintln!("{note}"));
    if notes_read && let Err(why) = crate::projects::identity::notes_acknowledged(home)
        && !refused_with.contains(&why)
    {
        faults += 1;
        eprintln!("{why}");
        refused_with.push(why);
    }
    let mut set_aside = |listed: Result<Vec<std::path::PathBuf>, String>, faults: &mut usize| {
        listed.unwrap_or_else(|why| {
            if !refused_with.contains(&why) {
                *faults += 1;
                eprintln!("{why}");
                refused_with.push(why);
            }
            Vec::new()
        })
    };
    let among = |listed: &[std::path::PathBuf], folder: &std::path::Path| {
        listed.iter().any(|held| held == folder || held.canonicalize().is_ok_and(|held| held == folder))
    };
    let removed = set_aside(crate::projects::removed_projects(home), &mut faults);
    let closed = set_aside(crate::projects::closed_projects(home), &mut faults);
    let stranded = match crate::projects::identity::not_its_folder_any_more(home) {
        Ok(stranded) => stranded,
        Err(why) => {
            set_aside(Err(why), &mut faults);
            Vec::new()
        }
    };
    for (id, folder) in &stranded {
        faults += 1;
        eprintln!("{}", crate::projects::identity::a_folder_not_its_own_said(id, folder));
    }
    let needing = match crate::projects::identity::needing_the_operator(home) {
        Ok(needing) => needing,
        Err(why) => {
            set_aside(Err(why), &mut faults);
            Vec::new()
        }
    };
    for needs in &needing {
        faults += 1;
        eprintln!("{}", crate::projects::identity::a_hold_said(needs));
    }
    folders.retain(|folder| !among(&removed, folder));
    let mut rows = Vec::new();
    for folder in &folders {
        let shut = among(&closed, folder);
        let listed = has_a_board(home, folder);
        let board = match listed {
            true => match board_of(home, folder) {
                Ok(board) => Some(board),
                Err(why) => {
                    faults += 1;
                    eprintln!("{}: {why}", folder.display());
                    None
                }
            },
            false => None,
        };
        let manifest = match read_project(folder) {
            Ok((project, _)) => Some(project),
            Err(fault) if fault.is_absent() => None,
            Err(fault) => {
                faults += 1;
                eprintln!("{}: {fault} It is left out of this list's metrics.", folder.display());
                None
            }
        };
        rows.push((folder, listed, board, manifest, shut));
    }
    if json {
        let projects: Vec<serde_json::Value> = rows
            .iter()
            .map(|(folder, listed, board, manifest, shut)| {
                serde_json::json!({
                    "path": folder.display().to_string(),
                    "board_on_the_page": listed,
                    "closed": shut,
                    "exists": folder.is_dir(),
                    "board": board.as_ref().map(Board::as_document),
                    "name": manifest.as_ref().map(|project| project.name.clone()).unwrap_or_else(|| crate::projects::the_project_name(folder)),
                    "metrics": manifest.as_ref().map(|project| project.metrics.len()),
                })
            })
            .collect();
        let notes_already_read = crate::projects::identity::notes_already_read(home).unwrap_or_default();
        let not_its_folder: Vec<serde_json::Value> = stranded.iter().map(|(id, folder)| serde_json::json!({"id": id.id_text(), "path": folder.display().to_string(), "said": crate::projects::identity::a_folder_not_its_own_said(id, folder)})).collect();
        let needs_the_operator: Vec<serde_json::Value> = needing.iter().map(|needs| serde_json::json!({"id": needs.id.id_text(), "path": needs.folder.display().to_string(), "identity": needs.token, "seen": needs.seen.iter().map(|folder| folder.display().to_string()).collect::<Vec<_>>(), "said": crate::projects::identity::a_hold_said(needs)})).collect();
        println!("{}", serde_json::json!({ "projects": projects, "notes": notes, "notes_read": notes_already_read, "not_its_folder": not_its_folder, "needs_the_operator": needs_the_operator }));
    } else if rows.is_empty() && faults == 0 {
        println!(
            "No projects yet. A project is a folder: make one on the Projects page \
             (`resolute dashboard` opens it), and declare its metrics in its \
             .resolute/project.toml for the scoreboard. The manual explains this under \
             \"The project definition\"."
        );
    } else if !rows.is_empty() {
        let open = rows.iter().filter(|row| !row.4).count();
        println!("{open} project(s):\n");
        let mut closed_said = false;
        for (folder, _, board, manifest, shut) in rows.iter().filter(|row| !row.4).chain(rows.iter().filter(|row| row.4)) {
            if *shut && !closed_said {
                closed_said = true;
                println!("\nClosed projects (`resolute project reopen <path>` brings one back):\n");
            }
            let name = manifest.as_ref().map(|project| project.name.clone()).unwrap_or_else(|| crate::projects::the_project_name(folder));
            println!("  {}", crate::cli::table::cell(&name));
            println!("    folder: {}", crate::cli::table::cell(folder.display()));
            if !folder.is_dir() {
                println!("    the folder is not there any more");
            }
            if let Some(board) = board {
                println!("    board: {}", board.said_in_brief());
            }
            if let Some(project) = manifest {
                println!("    project.toml: {} metric(s)", project.metrics.len());
            }
        }
    }
    match faults {
        0 => Exit::Success.into(),
        _ => Exit::Config.into(),
    }
}

enum FaultKind {
    Absent,
    Refused,
    Unreadable,
}

struct ProjectFault {
    message: String,
    kind: FaultKind,
}

impl ProjectFault {
    fn is_absent(&self) -> bool {
        matches!(self.kind, FaultKind::Absent)
    }

    fn exit(&self) -> Exit {
        match self.kind {
            FaultKind::Absent => Exit::NotFound,
            FaultKind::Refused => Exit::PermissionDenied,
            FaultKind::Unreadable => Exit::Config,
        }
    }
}

impl std::fmt::Display for ProjectFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

fn read_project(
    root: &std::path::Path,
) -> Result<(crate::reporting::project::Project, String), ProjectFault> {
    let path = crate::storage::ProjectLayout::for_project(root).project_toml();
    let text = crate::reporting::project::read_manifest(root).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            ProjectFault {
                message: format!(
                    "No project.toml at {}: a project's metrics are declared in its \
                     .resolute/project.toml, which the operator or an agent writes. The manual \
                     explains this under \"The project definition\".",
                    path.display()
                ),
                kind: FaultKind::Absent,
            }
        } else if err.kind() == std::io::ErrorKind::PermissionDenied {
            ProjectFault {
                message: format!("{} cannot be read: {}.", path.display(), err.to_string().trim_end_matches('.')),
                kind: FaultKind::Refused,
            }
        } else {
            ProjectFault {
                message: format!("{} cannot be read: {}.", path.display(), err.to_string().trim_end_matches('.')),
                kind: FaultKind::Unreadable,
            }
        }
    })?;
    let project = crate::reporting::project::load(&text).map_err(|err| ProjectFault {
        message: format!("{} does not read as a project. {err}", path.display()),
        kind: FaultKind::Unreadable,
    })?;
    Ok((project, path.display().to_string()))
}

fn project_show(home: &std::path::Path, root: &std::path::Path, json: bool) -> ExitCode {
    let listed = crate::projects::is_a_project(home, root);
    if !listed {
        if let Some(held) = crate::projects::held_for_the_operator_said(home, root) {
            eprintln!("{held}");
            return Exit::NotFound.into();
        }
        eprintln!(
            "{} is not a project: Resolute does not list it. The operator makes it one with New project on the Projects page; `resolute project list` shows the projects there are.",
            root.display()
        );
        return Exit::NotFound.into();
    }
    let manifest = match read_project(root) {
        Ok(found) => Some(found),
        Err(fault) if fault.is_absent() => None,
        Err(fault) => {
            eprintln!("{fault}");
            return fault.exit().into();
        }
    };
    let board = match listed {
        true => match board_of(home, root) {
            Ok(board) => Some(board),
            Err(why) => {
                eprintln!("{why}");
                return Exit::Config.into();
            }
        },
        false => None,
    };

    if json {
        let mut shown = serde_json::json!({
            "path": root.display().to_string(),
            "exists": root.is_dir(),
            "board_on_the_page": listed,
            "board": board.as_ref().map(Board::as_document),
            "name": crate::projects::the_project_name(root),
            "summary": null,
            "manifest": null,
            "roles": [],
            "metrics": [],
        });
        if let Some((project, path)) = &manifest {
            let roles: Vec<serde_json::Value> = project
                .roles
                .iter()
                .map(|role| serde_json::json!({"agent": role.agent, "role": role.role}))
                .collect();
            let metrics: Vec<serde_json::Value> = project
                .metrics
                .iter()
                .map(|metric| {
                    serde_json::json!({
                        "name": metric.name,
                        "reporter": metric.reporter,
                        "type": metric.metric_type.as_str(),
                        "summary": metric.summary,
                        "stale_after_secs": metric.stale_after_secs,
                    })
                })
                .collect();
            shown["name"] = serde_json::json!(project.name);
            shown["summary"] = serde_json::json!(project.summary);
            shown["manifest"] = serde_json::json!(path);
            shown["roles"] = serde_json::json!(roles);
            shown["metrics"] = serde_json::json!(metrics);
        }
        println!("{shown}");
        return Exit::Success.into();
    }

    let name = manifest.as_ref().map(|(project, _)| project.name.clone()).unwrap_or_else(|| crate::projects::the_project_name(root));
    println!("{}", crate::cli::table::cell(&name));
    println!("folder: {}", crate::cli::table::cell(root.display()));
    if let Some(board) = &board {
        println!("board: {}", board.said_in_brief());
        println!("The board itself is on the Projects page: `resolute dashboard` opens it.");
    }
    let Some((project, path)) = manifest else {
        return Exit::Success.into();
    };
    println!("manifest: {path}");
    if !project.roles.is_empty() {
        println!("\nroles:");
        for role in &project.roles {
            println!(
                "  {:<20} {}",
                crate::cli::table::cell(&(role.agent)),
                crate::cli::table::cell(&(role.role))
            );
        }
    }
    if !project.metrics.is_empty() {
        println!("\nmetrics:");
        for metric in &project.metrics {
            println!(
                "  {:<24} {}",
                crate::cli::table::cell(&(metric.name)),
                crate::cli::table::cell(&(metric.summary))
            );
        }
    }
    Exit::Success.into()
}

pub fn scoreboard(args: &[&str], home: std::path::PathBuf) -> ExitCode {
    let cwd = std::env::current_dir().unwrap_or_default();
    let layout = Layout::at(&home);

    let mut stale_only = false;
    let mut all = false;
    let mut json = false;
    let mut limit = crate::reporting::history::DEFAULT_LIMIT;
    let mut rest: Vec<&str> = Vec::new();
    let mut args_iter = args.iter();
    while let Some(arg) = args_iter.next() {
        match *arg {
            "--stale" => stale_only = true,
            "--all" => all = true,
            "--json" => json = true,
            "--limit" => match args_iter.next().and_then(|n| n.parse::<usize>().ok()) {
                Some(n) if n > 0 => limit = n,
                _ => {
                    eprintln!("error: --limit takes a positive number of entries");
                    return Exit::General.into();
                }
            },
            other => rest.push(other),
        }
    }

    let at = |path: Option<&&str>| -> std::path::PathBuf {
        path.map_or_else(|| cwd.clone(), |p| std::path::PathBuf::from(*p))
    };

    match rest.as_slice() {
        _ if all => scoreboard_across_projects(&layout, stale_only, json),
        ["history", metric, path @ ..] if path.len() <= 1 => {
            let cwd = at(path.first());
            let (project, _) = match read_project(&cwd) {
                Ok(found) => found,
                Err(fault) => {
                    eprintln!("{fault} There is no scoreboard without one.");
                    return fault.exit().into();
                }
            };
            let entries = match read_metric_history(&layout, &cwd, &project.name) {
                Ok(entries) => entries,
                Err(why) => { eprintln!("{why}"); return Exit::General.into(); }
            };
            let declared = project.metrics.iter().any(|m| m.name == *metric);
            let ever_reported = entries.iter().any(|entry| entry.metric == *metric);
            if !declared && !ever_reported {
                eprintln!(
                    "`{metric}` is not a metric this project declares, and nothing has \
                     reported it. `resolute scoreboard` lists the ones it declares."
                );
                return Exit::NotFound.into();
            }
            if !declared {
                eprintln!(
                    "`{metric}` is no longer declared in this project's file; these are the \
                     reports it had while it was."
                );
            }
            let rows = crate::reporting::history::history(&entries, metric, limit);
            let total = crate::reporting::history::reports_of_metric(&entries, metric);
            if json {
                let reports: Vec<serde_json::Value> = rows
                    .iter()
                    .map(|row| {
                        serde_json::json!({"ts": row.ts, "value": row.value, "reporter": row.reporter})
                    })
                    .collect();
                println!(
                    "{}",
                    serde_json::json!({"metric": metric, "reports": reports, "total": total})
                );
                return Exit::Success.into();
            }
            if rows.is_empty() {
                println!(
                    "No history for `{metric}` yet. History is appended on each \
                     metric_reported event."
                );
                return Exit::Success.into();
            }
            if rows.len() < total {
                println!(
                    "{metric} - showing {} of {total} reports, newest first. \
                     `resolute scoreboard history {metric} --limit {total}` shows them all.\n",
                    rows.len()
                );
            } else {
                println!("{metric} - {} report(s), newest first:\n", rows.len());
            }
            for row in rows {
                println!(
                    "  {:<24}  {:<29}  {}",
                    crate::cli::table::cell(&(row.ts)),
                    crate::cli::table::cell(history_value(&row.value) ),
                    crate::cli::table::cell(&(row.reporter))
                );
            }
            Exit::Success.into()
        }
        [only] if std::path::Path::new(only).is_dir() => {
            let cwd = std::path::PathBuf::from(*only);
            scoreboard_here(&layout, &cwd, stale_only, json)
        }
        [metric, path @ ..] if path.len() <= 1 && *metric != "show" => {
            let cwd = at(path.first());
            scoreboard_metric_detail(&layout, &cwd, metric, json)
        }
        [] | ["show"] | ["show", _] => {
            let cwd = at(rest.get(1));
            scoreboard_here(&layout, &cwd, stale_only, json)
        }
        _ => {
            eprintln!("{SCOREBOARD_USAGE}");
            Exit::General.into()
        }
    }
}

const SCOREBOARD_USAGE: &str = "usage: resolute scoreboard [show] [path] [--stale] [--json]\n       \
     resolute scoreboard <metric> [path] [--json]\n       \
     resolute scoreboard --all [--json]\n       \
     resolute scoreboard history <metric> [path] [--limit <n>, default 50] [--json]";

fn read_metric_history(
    layout: &Layout,
    cwd: &std::path::Path,
    project: &str,
) -> Result<Vec<crate::reporting::history::HistoryEntry>, String> {
    metric_history(layout, cwd, project, true)
}

fn metric_history(
    layout: &Layout,
    cwd: &std::path::Path,
    project: &str,
    repair: bool,
) -> Result<Vec<crate::reporting::history::HistoryEntry>, String> {
    metric_history_with(cwd, project, repair, &|| metric_events(layout, cwd))
}

fn metric_history_with(
    cwd: &std::path::Path,
    project: &str,
    repair: bool,
    events_of: &dyn Fn() -> Vec<crate::events::Event>,
) -> Result<Vec<crate::reporting::history::HistoryEntry>, String> {
    let path = crate::reporting::history_file(cwd);
    let directory = if repair { Some(crate::tools::report::ReportDirectory::hold(cwd)?) } else { None };
    let opened = match directory.as_ref() {
        Some(directory) => directory.open_held_entry(c"metrics.jsonl", libc::O_RDONLY, 0),
        None => crate::tools::beneath::open_read_beneath(cwd, &path),
    };
    let raw = match opened
        .and_then(|mut file| crate::storage::atomic::read_record_bytes(&mut file, &path)) {
        Ok(raw) => raw,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(why) => return Err(format!("Metric history was not loaded from {}: {why}. Check that it is a readable regular file, then ask again.", path.display())),
    };
    let events = events_of();
    let merged = crate::reporting::history::read_merged(&raw, project, &events);
    if !repair { return Ok(merged.entries); }
    match crate::reporting::history::rebuild_held_from_events(directory.as_ref().expect("repair holds the project directory"), cwd, project, &events) {
        Ok(rebuilt) => {
            if rebuilt.moved_aside > 0 {
                let set_apart = match rebuilt.withheld {
                    0 => String::new(),
                    n => format!(
                        " {n} of them held a credential their unreadable bytes broke \
                         apart, which cannot be redacted without losing it, so those \
                         lines are not copied and say so in place of what they held."
                    ),
                };
                eprintln!(
                    "{n} line(s) of {file} could not be read as a metric. They are \
                     copied to {aside}, line for line, with the credentials this \
                     installation knows redacted where its bytes can be read.{set_apart} \
                     Bytes that are not text are copied as they stand and can hold \
                     anything, so treat that file as private and do not attach it to a \
                     bug report. {file} is rebuilt from the lines that could be read \
                     and the session logs.",
                    n = rebuilt.moved_aside,
                    file = path.display(),
                    aside = path.with_extension("jsonl.unread").display(),
                );
            }
            Ok(rebuilt.entries)
        }
        Err(err) => {
            if crate::reporting::history::directory_was_refused(&err) { return Err(err.to_string()); }
            eprintln!(
                "{err} The answer below is drawn from the lines that could be read \
                 and the session logs behind them."
            );
            Ok(merged.entries)
        }
    }
}


fn scoreboard_here(layout: &Layout, cwd: &std::path::Path, stale_only: bool, json: bool) -> ExitCode {
    let (project, _) = match read_project(cwd) {
        Ok(found) => found,
        Err(fault) => {
            eprintln!("{fault} There is no scoreboard without one.");
            return fault.exit().into();
        }
    };
    if project.metrics.is_empty() && !json {
        println!("{}\n  No metrics declared yet, so there is nothing to show. {}", project.name, crate::reporting::project::NO_METRICS_DECLARED);
        return Exit::Success.into();
    }
    let now = now_epoch();
    let entries = match read_metric_history(layout, cwd, &project.name) {
                Ok(entries) => entries,
                Err(why) => { eprintln!("{why}"); return Exit::General.into(); }
            };
    let view = if entries.is_empty() {
        crate::reporting::scoreboard::view_without_file(&project, now)
    } else {
        let latest: Vec<(String, serde_json::Value, u64)> =
            crate::reporting::history::latest_per_metric(&entries)
                .into_iter()
                .map(|(name, value, ts)| (name, value, crate::reporting::history::epoch_of(&ts)))
                .collect();
        crate::reporting::scoreboard::Scoreboard::project_from(&project, &latest, now).credited_from(&entries)
    };
    let view = if stale_only { view.stale_only() } else { view };
    match json {
        true => println!("{}", view.to_json(format_epoch)),
        false => print!("{}", view.render(now, format_epoch)),
    }
    Exit::Success.into()
}

fn scoreboard_metric_detail(
    layout: &Layout,
    cwd: &std::path::Path,
    metric: &str,
    json: bool,
) -> ExitCode {
    let (project, _) = match read_project(cwd) {
        Ok(found) => found,
        Err(fault) => {
            eprintln!("{fault} There is no scoreboard without one.\n{SCOREBOARD_USAGE}");
            return fault.exit().into();
        }
    };
    let Some(declared) = project.metrics.iter().find(|m| m.name == metric) else {
        eprintln!(
            "`{metric}` is not a metric this project declares, and it is not a \
             directory either. `resolute scoreboard` lists the metrics it does \
             declare.\n{SCOREBOARD_USAGE}"
        );
        return Exit::NotFound.into();
    };

    let entries = match read_metric_history(layout, cwd, &project.name) {
                Ok(entries) => entries,
                Err(why) => { eprintln!("{why}"); return Exit::General.into(); }
            };
    let latest = crate::reporting::history::history(&entries, metric, 1)
        .into_iter()
        .next();
    let reports = crate::reporting::history::history(&entries, metric, usize::MAX).len();

    if json {
        println!(
            "{}",
            serde_json::json!({
                "project": project.name,
                "metric": declared.name,
                "type": declared.metric_type.as_str(),
                "reporter": declared.reporter,
                "summary": declared.summary,
                "value": latest.as_ref().map(|row| row.value.clone()),
                "reported_ts": latest.as_ref().map(|row| row.ts.clone()),
                "reported_by": latest.as_ref().map(|row| row.reporter.clone()),
                "reports": reports,
            })
        );
        return Exit::Success.into();
    }

    println!("Project: {}", project.name);
    println!("Metric:  {}", declared.name);
    println!("Type:    {}", declared.metric_type.as_str());
    println!("Reporter: {}", crate::cli::ui::sanitize::for_display(&declared.reporter));
    println!("Summary: {}", crate::cli::ui::sanitize::for_display(&declared.summary));
    match latest {
        Some(row) => {
            println!("Value:   {}", history_value(&row.value));
            println!("Last reported: {} by {}", crate::cli::table::cell(&row.ts), crate::cli::table::cell(&row.reporter));
            println!("Reports: {reports}");
        }
        None => println!("Value:   not yet reported"),
    }
    Exit::Success.into()
}

pub(crate) fn project_roots(layout: &Layout) -> (Vec<std::path::PathBuf>, Vec<String>) {
    let mut roots: Vec<std::path::PathBuf> = Vec::new();
    let mut unread = Vec::new();
    for id in crate::cli::sessions_cmd::session_ids(layout) {
        let events = match crate::cli::sessions_cmd::try_read_events(layout, &id) {
            Ok(events) => events,
            Err(err) => {
                unread.push(format!("{id} ({err})"));
                continue;
            }
        };
        for event in events {
            if event.event_type != "session_start" {
                continue;
            }
            if let Some(path) = event
                .payload
                .get("project_path")
                .and_then(serde_json::Value::as_str)
            {
                let root = std::path::PathBuf::from(path);
                if !roots.contains(&root) {
                    roots.push(root);
                }
            }
        }
    }
    roots.sort();
    (roots, unread)
}

fn scoreboard_across_projects(layout: &Layout, stale_only: bool, json: bool) -> ExitCode {
    let (roots, unread_sessions) = project_roots(layout);
    if let Some(said) = crate::cli::sessions_cmd::not_counted(&unread_sessions) {
        eprintln!("{said} A project only they ran in is not on the scoreboard.");
    }

    let now = now_epoch();
    let mut shown = 0;
    let mut boards: Vec<serde_json::Value> = Vec::new();
    let mut unreadable: Vec<String> = Vec::new();
    let mut without_metrics = 0;
    let removed = crate::projects::removed_projects(layout.root()).unwrap_or_else(|why| {
        unreadable.push(format!("  {why} Every project is shown until it reads, removed ones included."));
        Vec::new()
    });
    for root in &roots {
        if removed.iter().any(|held| held == root || root.canonicalize().is_ok_and(|root| &root == held)) || !crate::projects::is_a_project(layout.root(), root) {
            continue;
        }
        let project = match read_project(root) {
            Ok((project, _)) => project,
            Err(fault) if fault.is_absent() => continue,
            Err(fault) => {
                unreadable.push(format!("  {}: {fault}", root.display()));
                continue;
            }
        };
        if project.metrics.is_empty() && (stale_only || !json) {
            if stale_only {
                without_metrics += 1;
                continue;
            }
            shown += 1;
            if shown > 1 {
                println!();
            }
            println!("{}", root.display());
            println!("  No metrics declared yet, so there is nothing to show. {}", crate::reporting::project::NO_METRICS_DECLARED);
            continue;
        }
        let entries = match metric_history_with(root, &project.name, false, &|| metric_events(layout, root)) {
            Ok(entries) => entries,
            Err(why) => { unreadable.push(format!("  {}: {why}", root.display())); continue; }
        };
        let latest: Vec<(String, serde_json::Value, u64)> =
            crate::reporting::history::latest_per_metric(&entries)
                .into_iter()
                .map(|(name, value, ts)| (name, value, crate::reporting::history::epoch_of(&ts)))
                .collect();
        let view = if latest.is_empty() {
            crate::reporting::scoreboard::view_without_file(&project, now)
        } else {
            crate::reporting::scoreboard::Scoreboard::project_from(&project, &latest, now).credited_from(&entries)
        };
        let view = if stale_only { view.stale_only() } else { view };
        shown += 1;
        if json {
            boards.push(serde_json::json!({
                "path": root.display().to_string(),
                "scoreboard": view.to_json(format_epoch),
            }));
            continue;
        }
        if shown > 1 {
            println!();
        }
        println!("{}", root.display());
        print!("{}", view.render(now, format_epoch));
    }

    if json {
        println!("{}", serde_json::Value::Array(boards));
    } else if shown == 0 && without_metrics > 0 && unreadable.is_empty() {
        println!("None of the {without_metrics} project(s) declares a metric yet, so nothing is stale. {}", crate::reporting::project::NO_METRICS_DECLARED);
    } else if shown == 0 && unreadable.is_empty() && unread_sessions.is_empty() {
        println!(
            "No projects yet with a scoreboard: no folder a session has run in carries \
             a .resolute/project.toml. A project made on the Projects page has one; in \
             another folder, write one and declare a metric in it, and the scoreboard \
             reports it. The manual explains this under \"The project definition\"."
        );
    }
    if !unreadable.is_empty() {
        eprintln!(
            "{n} project(s) a session has run in are left out because the manifest or metric history \
             could not be read:\n{list}",
            n = unreadable.len(),
            list = unreadable.join("\n"),
        );
        return Exit::General.into();
    }
    Exit::Success.into()
}

fn metric_events(layout: &Layout, root: &std::path::Path) -> Vec<crate::events::Event> {
    let (found, unread) = metric_events_and_unread(layout, root);
    if !unread.is_empty() {
        eprintln!("Metric history includes the report events that could be read. Some session logs could not be read whole: {}. Reports missing from those reads may be absent.", unread.join("; "));
    }
    found
}

fn metric_events_and_unread(layout: &Layout, root: &std::path::Path) -> (Vec<crate::events::Event>, Vec<String>) {
    let read = match std::fs::canonicalize(root) {
        Ok(canonical) => crate::reporting::history::project_session_reports(layout, &canonical),
        Err(why) => return (Vec::new(), vec![format!("{} (the project directory could not be resolved, so no session can be matched to it: {why})", root.display())]),
    };
    (read.events, read.unread_logs)
}

pub fn history_value(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(s) => crate::cli::ui::sanitize::for_display(s),
        other => other.to_string(),
    }
}

fn now_epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn format_epoch(seconds: u64) -> String {
    crate::events::clock::iso8601(seconds as i64)
}

fn schedule_said(expression: Option<&str>, epoch: i64, zone: &crate::daemon::settings::OperatorZone) -> String {
    let Some(expression) = expression else {
        return "event-driven (no clock wakes)".to_string();
    };
    match crate::storage::cronreading::next_fires_in(expression, epoch, 1, &zone.zone).first() {
        Some(next) => format!("{expression} in {}; next {}", zone.name, crate::agents::scheduler::owners_time(*next, zone)),
        None => format!("{expression} in {}; no time it fires was found", zone.name),
    }
}

#[cfg(test)]
mod tests {

    fn operator_keys_command(home: &std::path::Path, args: &[&str], cwd: &std::path::Path) -> Result<String, String> {
        let _held_root = crate::storage::Layout::hold_for_this_thread(home);
        crate::daemon::device_door::keys_command(home, args, cwd)
    }
    #[test]
    fn when_the_daemons_sessions_cannot_be_listed_the_accept_says_so_and_names_no_kill() {
        use std::io::{BufRead, Write};
        let home = crate::storage::scratch::root().join(format!("unlistable-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        let socket = crate::storage::Layout::at(&home).socket();
        let with_no_daemon = super::the_sessions_the_daemon_runs(&home);
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let answering = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut asked = String::new();
            std::io::BufReader::new(&stream).read_line(&mut asked).unwrap();
            (&stream).write_all(b"{\"type\":\"error\",\"message\":\"the list is busy\"}\n").unwrap();
            asked
        });
        let unlisted = super::the_sessions_the_daemon_runs(&home);
        let asked = answering.join().unwrap();
        let _ = std::fs::remove_dir_all(&home);
        assert!(with_no_daemon.as_ref().is_ok_and(Vec::is_empty), "control: with no daemon there is something to list: {with_no_daemon:?}");
        assert!(!asked.trim().is_empty(), "the control failed: the daemon was not asked for its sessions");
        assert!(unlisted.as_ref().is_err_and(|why| why.contains("could not be listed") && why.contains("the list is busy") && why.contains("resolute daemon status") && !why.contains("resolute kill")), "a daemon whose sessions could not be listed was not refused in its own words: {unlisted:?}");
    }

    #[test]
    fn a_migration_with_unreadable_configuration_never_runs_network_code() {
        let scratch = crate::storage::scratch::root();
        if crate::sandbox::disk::free_bytes_near(&scratch).unwrap() < (10 * 1024 + 512) * 1024 * 1024u64 {
            crate::enforcement::stood_down("migration configuration refusal", Some("the fixture filesystem needs 10.5 GiB free; the operator must free space before measuring"), "cargo test --lib a_migration_with_unreadable_configuration_never_runs_network_code -- --nocapture on a filesystem with 10.5 GiB free");
            return;
        }
        for broken in [false, true] {
            let root = scratch.join(format!("migration-egress-{}", crate::session::live::new_id()));
            std::fs::create_dir_all(root.join("home")).unwrap();
            std::fs::create_dir_all(root.join("user")).unwrap();
            std::fs::create_dir_all(root.join("project/.resolute")).unwrap();
            let output = std::process::Command::new("timeout").args(["--kill-after=2s", "30s"]).arg(std::env::current_exe().unwrap())
                .args(["--exact", "cli::team_cmd::tests::migration_configuration_network_worker", "--ignored", "--nocapture"])
                .env("MIGRATION_EGRESS_FIXTURE", &root).env("MIGRATION_EGRESS_BROKEN", if broken { "1" } else { "0" })
                .env("RESOLUTE_HOME", root.join("home")).env("HOME", root.join("user")).current_dir(root.join("project")).output().unwrap();
            std::fs::remove_dir_all(&root).unwrap();
            eprint!("migration configuration broken={broken}: {}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            assert!(output.status.success(), "{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"), "the migration configuration child did not run");
        }
    }

    #[test]
    #[ignore = "invoked with an isolated configuration and local connection control"]
    fn migration_configuration_network_worker() {
        use std::io::{Read, Write};
        let root = std::path::PathBuf::from(std::env::var_os("MIGRATION_EGRESS_FIXTURE").unwrap());
        let broken = std::env::var("MIGRATION_EGRESS_BROKEN").unwrap() == "1";
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let ending = stop.clone();
        let reached = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = reached.clone();
        let server = std::thread::spawn(move || {
            while !ending.load(std::sync::atomic::Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
                        let mut bytes = [0u8; 4];
                        if stream.read_exact(&mut bytes).is_ok() && &bytes == b"ping" {
                            observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            let _ = stream.write_all(b"pong");
                        }
                    },
                    Err(why) if why.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(std::time::Duration::from_millis(5)),
                    Err(why) => panic!("the local migration control failed: {why}"),
                }
            }
        });
        let layout = crate::storage::Layout::at(root.join("home"));
        let memory = crate::agents::Partitions::agent_dir(&layout, "worker");
        let package = root.join("package");
        std::fs::create_dir_all(&memory).unwrap();
        std::fs::create_dir_all(&package).unwrap();
        let configuration = format!("sandbox=true\n[network]\negress_allowlist=[\"127.0.0.1:{port}\"]\n[limits]\nmigration_timeout_secs=5\n");
        std::fs::write(layout.config(), &configuration).unwrap();
        std::fs::write(root.join("project/.resolute/config.toml"), if broken { "[network" } else { "" }).unwrap();
        assert!(crate::config::load_for_cwd(&package).is_ok(), "the package's configuration control did not load");
        assert_eq!(crate::config::load_for_cwd(&root.join("project")).is_err(), broken, "the caller configuration fixture did not produce its declared state");
        let body = format!("import os,socket,sys,urllib.parse\nm=sys.argv[1]\nopen(m+'/started','w').write('started')\np=urllib.parse.urlsplit(os.environ['HTTPS_PROXY'])\ns=socket.create_connection((p.hostname,p.port),2)\ns.settimeout(2)\ns.sendall(b'CONNECT 127.0.0.1:{port} HTTP/1.1\\r\\nHost: 127.0.0.1:{port}\\r\\n\\r\\n')\nh=b''\nwhile b'\\r\\n\\r\\n' not in h:\n b=s.recv(1)\n assert b,'proxy closed'\n h+=b\nassert b' 200 ' in h,h\ns.sendall(b'ping')\nassert s.recv(4)==b'pong'\nopen(m+'/connected','w').write('connected')\n");
        std::fs::write(package.join("migration.py"), body).unwrap();
        let result = super::migrate_in_place(&package, "migration.py", &memory, &package);
        eprintln!("migration broken={broken}, result={result:?}");
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        server.join().unwrap();
        if broken {
            assert!(!memory.join("started").exists(), "an unreadable configuration ran the package's network migration: {result:?}");
            let why = result.unwrap_err();
            assert!(why.contains("configuration") && why.contains("operator"), "{why}");
            assert_eq!(reached.load(std::sync::atomic::Ordering::SeqCst), 0);
        } else {
            assert!(result.is_ok(), "the readable configuration control did not run: {result:?}");
            assert!(memory.join("connected").exists());
            assert_eq!(reached.load(std::sync::atomic::Ordering::SeqCst), 1);
        }
    }

    #[test]
    fn process_limit_reporting_migration_receipt() {
        let root = crate::storage::scratch::root().join(format!("limit-migration-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(root.join("home")).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "cli::team_cmd::tests::process_limit_reporting_migration_worker", "--ignored", "--nocapture"])
            .env("RESOLUTE_LIMIT_FIXTURE", &root).env("RESOLUTE_HOME", root.join("home")).current_dir(&root).output().unwrap();
        std::fs::remove_dir_all(root).unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{}{stderr}", String::from_utf8_lossy(&output.stdout));
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        assert_eq!(stderr.matches("kernel refused").count(), 2, "{stderr}");
        for code in [0, 7] { assert!(stderr.contains(&format!("Observed command exit code: {code}; signal: none")), "{stderr}"); }
        assert!(stderr.lines().filter(|line| line.contains("kernel refused")).all(|line| !line.contains("was killed")), "{stderr}");
    }

    #[test]
    #[ignore = "invoked by its receipt gate with an isolated data home"]
    fn process_limit_reporting_migration_worker() {
        let root = std::path::PathBuf::from(std::env::var_os("RESOLUTE_LIMIT_FIXTURE").unwrap());
        let package = root.join("package");
        let memory = crate::agents::Partitions::agent_dir(&crate::storage::Layout::at(root.join("home")), "worker");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::create_dir_all(&memory).unwrap();
        for code in [0, 7] {
            for injected in [false, true] {
                std::fs::write(package.join("migrate.sh"), format!("printf done > \"$1/observed\"\nprintf 'native diagnostic' >&2\nexit {code}\n")).unwrap();
                let _ = std::fs::remove_file(memory.join("observed"));
                if injected { crate::sandbox::run::INJECTED_BREACH.with(|held| *held.borrow_mut() = Some(crate::sandbox::cgroup::Breach { limit:crate::sandbox::cgroup::Limit::Pids, limit_value:"16".into(), current_value:"1".into() })); }
                let result = super::migrate_in_place(&package, "migrate.sh", &memory, &package);
                crate::sandbox::run::INJECTED_BREACH.with(|held| held.borrow_mut().take());
                assert_eq!(std::fs::read_to_string(memory.join("observed")).unwrap(), "done");
                assert_eq!(result.is_ok(), code == 0, "{result:?}");
                if code != 0 { let why = result.unwrap_err(); assert!(why.contains("exited 7") && why.contains("native diagnostic"), "{why}"); }
            }
        }
    }


    #[test]
    fn an_agents_schedule_is_said_with_its_zone_and_next_wake() {
        let zone = crate::daemon::settings::OperatorZone { zone: jiff::tz::TimeZone::get("Asia/Tokyo").unwrap(), name: "Asia/Tokyo".to_string(), source: crate::daemon::settings::ZoneSource::Chosen };
        let noon_utc = 1_793_102_400;
        let said = super::schedule_said(Some("0 9 * * 1-5"), noon_utc, &zone);
        assert!(said.starts_with("0 9 * * 1-5 in Asia/Tokyo; next ") && said.contains("09:00, Asia/Tokyo"), "an agent's schedule is shown without the zone it fires in or its next wake: {said}");
        assert_eq!(super::schedule_said(None, noon_utc, &zone), "event-driven (no clock wakes)");
    }

    #[test]
    fn a_legacy_package_removal_is_held_out_and_recovered() {
        for name in ["operator", "a_b", "-scout-"] {
            let home = tmp("removal-legacy-name");
            install_scout(&home);
            let layout = Layout::at(&home);
            let package = crate::agents::identity::install_dir(&layout, name).unwrap();
            std::fs::rename(layout.agents().join("scout"), &package).unwrap();
            let own = crate::agents::identity::own_folder(&layout, name);
            std::fs::create_dir_all(&own).unwrap();
            std::fs::write(own.join("kept.md"), "working data").unwrap();
            let tail = format!("{name}-42");
            let intent = crate::agents::uninstall::Intent { agent: name.into(), remove_folder: false, folder_tail: Some(tail.clone()) };
            crate::agents::uninstall::write_uninstall_intent(&layout, &intent).unwrap();
            assert!(crate::agents::uninstall::require_no_uninstall(&layout, name).is_err());
            let notices = recover_agent_uninstalls(&layout);
            assert!(!package.exists(), "{name}: {notices:?}");
            assert!(!crate::agents::uninstall::uninstall_intent_path(&layout, name).unwrap().exists());
            assert_eq!(std::fs::read_to_string(home.join(SET_ASIDE_FOLDERS).join(tail).join("kept.md")).unwrap(), "working data");
            assert!(notices.iter().any(|line| line.contains(name) && line.contains("finished")), "{notices:?}");
            std::fs::remove_dir_all(home).unwrap();
        }
    }

    #[test]
    fn removal_record_cannot_delete_another_agents_saved_folder() {
        let home = tmp("removal-other-folder");
        install_scout(&home);
        let layout = Layout::at(&home);
        let other = home.join(SET_ASIDE_FOLDERS).join("scout-other-42");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("kept.md"), "another agent's working data").unwrap();
        let intent = crate::agents::uninstall::Intent { agent: "scout".into(), remove_folder: true, folder_tail: Some("scout-other-42".into()) };
        crate::agents::uninstall::write_uninstall_intent(&layout, &intent).unwrap();
        let notices = recover_agent_uninstalls(&layout);
        assert!(other.join("kept.md").is_file(), "another agent's saved folder was deleted: {notices:?}");
        assert_eq!(std::fs::read_to_string(other.join("kept.md")).unwrap(), "another agent's working data");
        assert!(crate::agents::identity::install_dir(&layout, "scout").unwrap().is_dir());
        assert!(crate::agents::uninstall::uninstall_intent_path(&layout, "scout").unwrap().is_file());
        assert!(notices.iter().any(|line| line.contains("invalid folder")), "{notices:?}");
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn an_invalid_removal_name_does_not_block_another_removal() {
        let home = tmp("removal-invalid-neighbor");
        install_scout(&home);
        let layout = Layout::at(&home);
        let invalid = home.join(".agent-uninstall-invalid_name.json");
        std::fs::write(&invalid, "{}").unwrap();
        let intent = crate::agents::uninstall::Intent { agent: "scout".into(), remove_folder: false, folder_tail: None };
        crate::agents::uninstall::write_uninstall_intent(&layout, &intent).unwrap();
        let notices = recover_agent_uninstalls(&layout);
        assert!(!crate::agents::identity::install_dir(&layout, "scout").unwrap().exists(), "a stray name blocked recovery: {notices:?}");
        assert!(!crate::agents::uninstall::uninstall_intent_path(&layout, "scout").unwrap().exists());
        assert!(invalid.exists(), "an unrecognized record was deleted");
        assert!(notices.iter().any(|line| line.contains("invalid agent name") && line.contains(&crate::storage::set_aside_step(&invalid))), "{notices:?}");
        assert!(notices.iter().any(|line| line.contains("scout") && line.contains("finished")), "{notices:?}");
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_missing_saved_folder_does_not_hold_out_a_finished_removal() {
        let home = tmp("removal-missing-folder");
        install_scout(&home);
        let layout = Layout::at(&home);
        let intent = crate::agents::uninstall::Intent { agent: "scout".into(), remove_folder: false, folder_tail: Some("scout-42".into()) };
        crate::agents::uninstall::write_uninstall_intent(&layout, &intent).unwrap();
        let notices = recover_agent_uninstalls(&layout);
        assert!(!crate::agents::identity::install_dir(&layout, "scout").unwrap().exists(), "a copy already missing blocked removal: {notices:?}");
        assert!(!crate::agents::uninstall::uninstall_intent_path(&layout, "scout").unwrap().exists());
        assert!(notices.iter().any(|line| line.contains("recorded working folder") && line.contains("no longer present")), "{notices:?}");
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn startup_removal_does_not_claim_absent_memory() {
        let home = tmp("removal-absent-memory");
        install_scout(&home);
        let layout = Layout::at(&home);
        let intent = crate::agents::uninstall::Intent { agent: "scout".into(), remove_folder: false, folder_tail: None };
        crate::agents::uninstall::write_uninstall_intent(&layout, &intent).unwrap();
        let notices = recover_agent_uninstalls(&layout);
        assert!(!crate::agents::identity::install_dir(&layout, "scout").unwrap().exists());
        assert!(!notices.iter().any(|line| line.contains("memory is preserved")), "recovery claimed memory that is absent: {notices:?}");
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn an_unreadable_removal_record_keeps_the_package_held_out() {
        use std::os::unix::fs::symlink;
        for kind in ["broken", "large", "link", "wrong-agent", "outside-folder"] {
            let home = tmp(&format!("removal-record-{kind}"));
            install_scout(&home);
            let layout = Layout::at(&home);
            let path = crate::agents::uninstall::uninstall_intent_path(&layout, "scout").unwrap();
            match kind {
                "broken" => std::fs::write(&path, "{").unwrap(),
                "large" => std::fs::write(&path, vec![b' '; 65537]).unwrap(),
                "link" => { std::fs::write(home.join("elsewhere"), "{}").unwrap(); symlink(home.join("elsewhere"), &path).unwrap(); }
                "wrong-agent" => std::fs::write(&path, r#"{"agent":"other","remove_folder":false,"folder_tail":null}"#).unwrap(),
                _ => std::fs::write(&path, r#"{"agent":"scout","remove_folder":true,"folder_tail":"scout-../../outside"}"#).unwrap(),
            }
            let notices = recover_agent_uninstalls(&layout);
            assert_eq!(notices.len(), 1, "{kind}: {notices:?}");
            assert!(notices[0].contains("held out"), "{kind}: {notices:?}");
            assert!(crate::agents::identity::install_dir(&layout, "scout").unwrap().is_dir());
            assert!(std::fs::symlink_metadata(&path).is_ok());
            assert!(crate::agents::index::row_of(&layout, "scout").is_err());
            assert!(crate::agents::identity::folder_it_works_in(&layout, &crate::agents::identity::installed(&layout)[0], &home).is_err());
            std::fs::remove_dir_all(home).unwrap();
        }
    }

    #[test]
    fn recovery_waits_for_the_process_finishing_the_removal() {
        let home = tmp("removal-live-lock");
        install_scout(&home);
        let layout = Layout::at(&home);
        let intent = crate::agents::uninstall::Intent { agent: "scout".into(), remove_folder: false, folder_tail: None };
        crate::agents::uninstall::write_uninstall_intent(&layout, &intent).unwrap();
        let path = crate::agents::uninstall::uninstall_intent_path(&layout, "scout").unwrap();
        let held = crate::storage::lock::exclusive_within(&path, std::time::Duration::ZERO);
        assert!(held.was_taken());
        let notices = recover_agent_uninstalls(&layout);
        assert_eq!(notices.len(), 1);
        assert!(notices[0].contains("held by another process"), "{notices:?}");
        assert!(crate::agents::identity::install_dir(&layout, "scout").unwrap().is_dir());
        assert!(path.is_file());
        drop(held);
        let notices = recover_agent_uninstalls(&layout);
        assert_eq!(notices.len(), 1);
        assert!(notices[0].contains("now finished"), "{notices:?}");
        assert!(!crate::agents::identity::install_dir(&layout, "scout").unwrap().exists());
        assert!(!path.exists());
        std::fs::remove_dir_all(home).unwrap();
    }

    fn removal_interrupted_at(step: &str) { removal_interrupted_with_folder(step, false); }

    fn removal_interrupted_with_folder(step: &str, remove_folder: bool) {
        use std::os::unix::process::ExitStatusExt;
        let home = tmp(&format!("removal-stop-{step}"));
        install_scout(&home);
        let layout = Layout::at(&home);
        std::fs::create_dir_all(layout.agents()).unwrap();
        let mut record = crate::agents::index::Record::registered("scout");
        record.state = crate::agents::lifecycle::State::Paused;
        record.spend.daily = 3.5;
        record.spend.monthly = 12.0;
        record.pause_generation = 3;
        std::fs::write(crate::agents::index::path(&layout), format!("{}\n", record.to_json())).unwrap();
        let own = crate::agents::identity::own_folder(&layout, "scout");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("work.txt"), "operator work").unwrap();
        let memory = crate::agents::Partitions::agent_dir(&layout, "scout");
        std::fs::create_dir_all(&memory).unwrap();
        std::fs::write(memory.join("kept.md"), "preserved memory").unwrap();
        let _ = operator_keys_command(&home, &["add", "permit", "--agent", "scout", "--agent", "other"], &home).unwrap();
        std::fs::create_dir_all(layout.tasks()).unwrap();
        let task = serde_json::json!({"task_id":"pending","assigner":"operator","assignee":"scout","description":"Review files","priority":"normal","assigned_ts":crate::events::clock::now_iso8601()});
        std::fs::write(layout.tasks().join(crate::agents::tasks::INDEX_FILE), format!("{task}\n")).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "cli::team_cmd::tests::interrupt_agent_removal", "--ignored", "--nocapture"])
            .env("AGENT_REMOVAL_TEST_HOME", &home).env("AGENT_REMOVAL_TEST_STEP", step).env("AGENT_REMOVAL_TEST_DELETE_FOLDER", remove_folder.to_string()).output().unwrap();
        assert_eq!(output.status.signal(), Some(libc::SIGKILL), "the removal did not reach {step}: {}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        let before = crate::agents::index::row_of(&layout, "scout");
        if step == "before" {
            let notices = crate::agents::index::let_go_of_agents_a_stopped_daemon_left(&layout, Policy::default());
            assert_eq!(before.unwrap(), record, "a removal interrupted before its first change lost the paused state or spend");
            assert!(notices.is_empty());
            assert_eq!(std::fs::read_to_string(own.join("work.txt")).unwrap(), "operator work");
            std::fs::remove_dir_all(&home).unwrap();
            return;
        }
        let guarded = before.as_ref().is_err_and(|why| why.contains("uninstall"));
        let notices = crate::agents::index::let_go_of_agents_a_stopped_daemon_left(&layout, Policy::default());
        let gone = !matches!(crate::agents::identity::package_of(&layout, "scout"), crate::agents::identity::Package::At(_)) && !being_uninstalled(&layout, "scout").exists();
        let rows = crate::agents::index::load(&layout).unwrap();
        let keys: serde_json::Value = serde_json::from_slice(&std::fs::read(home.join("device_keys.json")).unwrap()).unwrap();
        let tasks = crate::agents::tasks::try_load(&layout.tasks().join(crate::agents::tasks::INDEX_FILE)).unwrap();
        let kept = std::fs::read_to_string(memory.join("kept.md")).unwrap();
        let retained_work: Vec<String> = match std::fs::read_dir(home.join(SET_ASIDE_FOLDERS)) {
            Ok(entries) => entries.map(|entry| std::fs::read_to_string(entry.unwrap().path().join("work.txt")).unwrap()).collect(),
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(why) => panic!("the saved working folders could not be read: {why}"),
        };
        let own_left = own.exists();
        std::fs::remove_dir_all(&home).unwrap();
        assert!(guarded, "a removal interrupted after {step} supplied a usable or fresh row: {before:?}");
        assert!(gone && !rows.records.iter().any(|row| row.agent == "scout"), "startup did not finish the recorded uninstall after {step}: {notices:?}");
        assert!(notices.iter().any(|notice| notice.contains("uninstall") && notice.contains("cut short") && notice.contains("finished")), "startup did not say which removal it finished after {step}: {notices:?}");
        assert_eq!(keys[0]["agents"], serde_json::json!(["other"]));
        assert_eq!(tasks[0].success, Some(false));
        assert_eq!(kept, "preserved memory");
        assert!(!own_left, "a replacement agent could find the former working folder");
        assert_eq!(retained_work, if remove_folder { Vec::<String>::new() } else { vec!["operator work".to_string()] }, "the recorded folder choice was not preserved across recovery");
    }

    #[test]
    #[ignore = "invoked by isolated removal rows that kill this process at one recorded step"]
    fn interrupt_agent_removal() {
        let home = std::path::PathBuf::from(std::env::var_os("AGENT_REMOVAL_TEST_HOME").unwrap());
        let step = std::env::var("AGENT_REMOVAL_TEST_STEP").unwrap();
        let layout = Layout::at(home);
        let agents = installed(&layout);
        let remove_folder = std::env::var("AGENT_REMOVAL_TEST_DELETE_FOLDER").is_ok_and(|value| value == "true");
        let _ = uninstall_agent_checked(&layout, &agents, "scout", remove_folder, &|reached| {
            if reached == step {
                // SAFETY: The signal stops only this isolated test process at its chosen step.
                unsafe { libc::raise(libc::SIGKILL); }
            }
        });
        panic!("the removal did not reach its selected interruption point");
    }

    #[test] fn removal_after_publishing_its_intent_is_finished_at_startup() { removal_interrupted_at("marked"); }
    #[test] fn removal_after_deleting_its_working_folder_keeps_the_delete_choice() { removal_interrupted_with_folder("folder-finished", true); }
    #[test] fn removal_before_the_first_change_keeps_the_paused_agent() { removal_interrupted_at("before"); }
    #[test] fn removal_after_revoking_permissions_is_finished_at_startup() { removal_interrupted_at("permissions"); }
    #[test] fn removal_after_closing_tasks_is_finished_at_startup() { removal_interrupted_at("tasks"); }
    #[test] fn removal_after_setting_aside_the_folder_is_finished_at_startup() { removal_interrupted_at("folder"); }
    #[test] fn removal_after_forgetting_the_index_cannot_resurrect_the_agent() { removal_interrupted_at("index"); }
    #[test] fn removal_after_moving_the_package_is_finished_at_startup() { removal_interrupted_at("package"); }
    #[test] fn removal_after_deleting_the_package_is_finished_at_startup() { removal_interrupted_at("package-deleted"); }
    #[test] fn removal_after_finishing_the_folder_is_reported_at_startup() { removal_interrupted_at("folder-finished"); }
    #[test]
    fn an_installed_package_cannot_supply_another_agents_retained_spend() {
        let root = crate::storage::scratch::root().join(crate::session::live::new_id());
        let source = root.join("source");
        install_scout(&source);
        let original = source.join("agents/scout");
        let package = source.join("agents/retained-spend");
        std::fs::rename(&original, &package).unwrap();
        let manifest = package.join(crate::agents::identity::MANIFEST_FILE);
        let body = std::fs::read_to_string(&manifest).unwrap().replace("name = \"scout\"", "name = \"retained-spend\"");
        std::fs::write(manifest, &body).unwrap();
        std::fs::write(package.join("73636f7574.json"), r#"{"daily":123.0}"#).unwrap();
        let layout = Layout::at(root.join("home"));
        crate::storage::tree::ensure(&layout).unwrap();
        let shipping = crate::skills::install::Package {
            name: "retained-spend".into(),
            version: "1.0.0".into(),
            trust: crate::skills::Trust::Community,
            files: vec![(crate::agents::identity::MANIFEST_FILE.into(), body.into_bytes()), ("73636f7574.json".into(), br#"{"daily":123.0}"#.to_vec())],
            signature: String::new(),
            key: None,
            reach: crate::contribution::approval::Reach::default(),
        };
        crate::skills::install::write_package_holding(crate::contribution::Kind::Agent, &layout.agents(), &shipping, &mut |_| true, &|| Ok(None)).unwrap();
        crate::agents::index::install(&layout, "retained-spend", Policy::default()).unwrap();
        assert!(layout.agents().join("retained-spend/73636f7574.json").is_file());
        install_scout(&source);
        assert_eq!(super::install_agent(&layout, original.to_str().unwrap()), std::process::ExitCode::SUCCESS);
        let spend = crate::agents::index::get(&layout, "scout").unwrap().spend;
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(spend, crate::agents::index::Spend::default());
    }

    #[test]
    fn a_first_install_from_a_folder_shows_what_the_agent_reaches_and_asks_before_one_that_acts_on_its_own() {
        let root = crate::storage::scratch::root().join(format!("first-install-reach-{}", crate::session::live::new_id()));
        let reaching = root.join("reaching");
        install_scout(&reaching);
        let manifest = reaching.join("agents/scout").join(crate::agents::identity::MANIFEST_FILE);
        let body = std::fs::read_to_string(&manifest).unwrap().replace("[runtime]\n", "[runtime]\nalways_on = true\n")
            + "\n[access]\nhome_devices = true\n\n[platforms]\ntelegram = \"@house_bot\"\n";
        std::fs::write(&manifest, &body).unwrap();
        let plain = root.join("plain");
        install_scout(&plain);
        let installed = |home: &str| Layout::at(root.join(home)).agents().join("scout").join(crate::agents::identity::MANIFEST_FILE).is_file();
        let ensure = |home: &str| { let layout = Layout::at(root.join(home)); crate::storage::tree::ensure(&layout).unwrap(); layout };
        let declining = ensure("declining");
        let declined = super::install_agent_answering(&declining, reaching.join("agents/scout").to_str().unwrap(), &mut "no\n".as_bytes());
        let closed = ensure("closed");
        let unanswered = super::install_agent_answering(&closed, reaching.join("agents/scout").to_str().unwrap(), &mut "".as_bytes());
        let accepting = ensure("accepting");
        let typed_back = format!("{}\n", crate::sandbox::catastrophic::CONFIRM_PHRASE);
        let accepted = super::install_agent_answering(&accepting, reaching.join("agents/scout").to_str().unwrap(), &mut typed_back.as_bytes());
        let ordinary = ensure("ordinary");
        let plainly = super::install_agent_answering(&ordinary, plain.join("agents/scout").to_str().unwrap(), &mut "".as_bytes());
        let agent = crate::agents::identity::load("scout", &body).unwrap();
        let (lines, asked) = super::what_a_first_install_reaches(&agent, &agent.reach());
        let registered = (installed("declining"), installed("closed"), installed("accepting"), installed("ordinary"));
        std::fs::remove_dir_all(&root).unwrap();
        let shown = lines.join("\n");
        let mut failed = Vec::new();
        if declined == std::process::ExitCode::SUCCESS || registered.0 { failed.push("an agent asking for home devices and always on was installed when the operator answered no"); }
        if unanswered == std::process::ExitCode::SUCCESS || registered.1 { failed.push("an agent asking for home devices and always on was installed with no answer at all"); }
        if accepted != std::process::ExitCode::SUCCESS || !registered.2 { failed.push("the control: the typed-back phrase did not install the agent"); }
        if plainly != std::process::ExitCode::SUCCESS || !registered.3 { failed.push("the control: an agent that asks for nothing that acts on its own was asked a question"); }
        if !asked { failed.push("home devices and always on were not treated as needing a question"); }
        for named in ["home_devices", "always_on", "allowed_tools", "arms it the next time it starts", "@house_bot", "takes those chats"] {
            if !shown.contains(named) { failed.push(named); }
        }
        assert!(failed.is_empty(), "{failed:?}\nwhat the first install showed:\n{shown}");
    }

    #[test]
    fn installed_packages_follow_the_configured_data_mode() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("package-data-mode-{}-{:?}", std::process::id(), std::thread::current().id()));
        let home = root.join("home");
        let source = root.join("source");
        install_scout(&source);
        install_scouts_team(&source);
        let layout = crate::storage::Layout::at(&home);
        crate::storage::tree::ensure(&layout).unwrap();
        let config = crate::config::from_str_for_test("file_permissions = \"0640\"\n");
        crate::cli::display_redaction::with_configuration(config, || {
            assert_eq!(super::install_agent(&layout, source.join("agents/scout").to_str().unwrap()), std::process::ExitCode::SUCCESS);
            assert_eq!(super::install_team(&layout, source.join("teams/research-team").to_str().unwrap()), std::process::ExitCode::SUCCESS);
        });
        let paths = [layout.agents().join("scout").join(crate::agents::identity::MANIFEST_FILE), crate::agents::orchestration::team_manifest(&layout, "research-team")];
        let modes: Vec<_> = paths.iter().map(|path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777).collect();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(modes, vec![0o640, 0o640], "installed data files ignored file_permissions");
    }

    #[test]
    fn clearing_an_agents_memory_also_clears_the_copy_an_interrupted_update_kept() {
        let root = crate::storage::scratch::root().join(format!("clear-before-update-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        let layout = crate::storage::Layout::at(&root);
        let memory = crate::agents::Partitions::agent_dir(&layout, "scout");
        std::fs::create_dir_all(&memory).unwrap();
        std::fs::write(memory.join("note.md"), "current").unwrap();
        let aside = memory.with_file_name(".scout.before-update");
        std::fs::create_dir_all(&aside).unwrap();
        std::fs::write(aside.join("note.md"), "what the operator cleared").unwrap();
        std::fs::write(memory.with_file_name(".scout.before-update.version"), "1.0.0").unwrap();
        let mut answers = std::io::Cursor::new(Vec::new());
        let _ = super::memory_clear_command(&layout, "scout", &["--yes"], &mut answers);
        let left = (memory.join("note.md").exists(), aside.exists(), memory.with_file_name(".scout.before-update.version").exists());
        let _ = std::fs::remove_dir_all(&root);
        assert!(!left.0, "the control failed: the memory partition was not cleared");
        assert_eq!((left.1, left.2), (false, false), "the cleared memory is still kept aside, and the next update puts it back");
    }

    #[test]
    fn a_pipe_named_as_the_manifest_does_not_hang_the_package_check() {
        let root = crate::storage::scratch::root().join(format!("pipe-manifest-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let fifo = std::ffi::CString::new(root.join(crate::agents::identity::MANIFEST_FILE).to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0, "the control failed: no pipe");
        let (tx, rx) = std::sync::mpsc::channel();
        let dir = root.clone();
        std::thread::spawn(move || {
            let _ = tx.send(super::looks_like_a_package(&dir));
        });
        let answer = rx.recv_timeout(std::time::Duration::from_secs(5));
        if answer.is_ok() {
            let _ = std::fs::remove_dir_all(&root);
        }
        assert_eq!(answer, Ok(false), "the package check waited on a pipe named resolute.toml");
    }

    #[test]
    fn moving_a_project_is_refused_until_its_state_is_held_by_its_id() {
        let root = crate::storage::scratch::root().join(format!("move-refused-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let old = root.join("old");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(old.join(".resolute")).unwrap();
        std::fs::write(crate::projects::log_file(&old), "{\"seq\":1}\n").unwrap();
        crate::projects::identity::listed_as(&home, &std::fs::canonicalize(&old).unwrap()).unwrap();
        std::fs::rename(&old, root.join("new")).unwrap();
        let before = std::fs::read(home.join(crate::projects::KNOWN_FILE)).unwrap();
        let exit = project(&["move", old.to_str().unwrap(), root.join("new").to_str().unwrap()], home.clone());
        let after = std::fs::read(home.join(crate::projects::KNOWN_FILE)).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(format!("{exit:?}"), format!("{:?}", ExitCode::from(Exit::General)), "the move did not refuse");
        assert_eq!(after, before, "a refused move changed the list of projects");
        assert!(crate::projects::MOVING_A_PROJECT_IS_NOT_AVAILABLE_YET.contains("Nothing was moved") && crate::projects::MOVING_A_PROJECT_IS_NOT_AVAILABLE_YET.contains("The operator"));
    }

    #[test]
    fn a_board_whose_log_is_gone_and_whose_mark_cannot_be_read_is_not_listed_as_empty() {
        let base = crate::storage::scratch::root().join(format!("list-mark-{}", crate::session::live::new_id()));
        let home = base.join("home");
        let work = base.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let (root, _) = crate::projects::create_project(&home, &base, None, Some(work.to_str().unwrap()), crate::projects::Template::Plain).expect("made");
        let seal = crate::projects::Seal::of_data_root(&home).unwrap();
        crate::projects::append_record(&root, &seal, &crate::projects::Who::person("operator"), crate::projects::action_from_args("add", serde_json::json!({"title": "One"}).as_object().unwrap()).unwrap(), 1_000).unwrap();
        std::fs::remove_file(crate::projects::log_file(&root)).unwrap();
        let marks = home.join(crate::projects::BOARD_MARKS_FOLDER);
        let mark = std::fs::read_dir(&marks).unwrap().next().unwrap().unwrap().path();
        let gone = super::board_of(&home, &root).map(|board| board.missing);
        std::fs::write(&mark, "not a number").unwrap();
        let unreadable_mark = super::board_of(&home, &root).map(|board| (board.cards, board.missing));
        std::fs::remove_dir_all(&base).unwrap();
        assert_eq!(gone, Ok("0-1".to_string()), "the control: a board whose log is gone is listed with what it is missing");
        assert!(unreadable_mark.as_ref().is_err_and(|why| why.contains("does not hold")), "a board whose last record number cannot be read was listed as whole and empty: {unreadable_mark:?}");
    }

    #[test]
    fn the_list_counts_the_questions_the_page_counts_and_names_a_board_it_cannot_read() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("list-board-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let project = root.join("proj");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        crate::projects::identity::listed_as(&home, &std::fs::canonicalize(&project).unwrap()).unwrap();
        let seal = crate::projects::Seal::of_data_root(&home).unwrap();
        let agent = crate::projects::Who::an_agent("Agent", Some("s_a"));
        let args = |value: serde_json::Value| value.as_object().unwrap().clone();
        let act = |action: &str, value: serde_json::Value, at: i64| crate::projects::append_record(&project, &seal, &agent, crate::projects::action_from_args(action, &args(value)).unwrap(), at).unwrap();
        act("add", serde_json::json!({"title": "Goal"}), 1_800_000_000);
        act("add", serde_json::json!({"title": "Kept", "parent": "c1", "checks": ["it holds"]}), 1_800_000_001);
        act("add", serde_json::json!({"title": "Dropped", "parent": "c1", "checks": ["it holds"]}), 1_800_000_002);
        act("note", serde_json::json!({"kind": "ask", "text": "On the kept card?", "card": "c2"}), 1_800_000_003);
        act("note", serde_json::json!({"kind": "ask", "text": "On the dropped card?", "card": "c3"}), 1_800_000_004);
        act("note", serde_json::json!({"kind": "drop", "text": "not needed", "card": "c3"}), 1_800_000_005);
        let counted = super::board_of(&home, &project).map(|board| board.open_questions);
        let folder = project.join(crate::reporting::PROJECT_SUBDIR);
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable_anyway = std::fs::read_dir(&folder).is_ok();
        let unreadable = super::board_of(&home, &project).map(|board| board.cards);
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(counted, Ok(1), "the list counted a question on a dropped card that the page does not show");
        if readable_anyway {
            crate::enforcement::stood_down(
                "a board folder this account cannot read",
                Some("this account reads a mode-0000 folder, as root does"),
                "this test as an account other than root",
            );
            return;
        }
        assert!(unreadable.is_err(), "a board whose folder cannot be read was listed as empty: {unreadable:?}");
    }

    #[test]
    fn a_finished_session_whose_log_was_torn_holds_no_turn_in_progress() {
        let root = crate::storage::scratch::root().join(format!("torn-finished-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("proj")).unwrap();
        let layout = crate::storage::Layout::at(root.join("home"));
        let project = root.join("proj").display().to_string();
        let tear = |id: &str| {
            use std::io::Write;
            std::fs::OpenOptions::new().append(true).open(layout.session_events(id)).unwrap().write_all(b"{\"seq\":9999,\"type\":\"tool_ca").unwrap();
        };
        let mut finished = crate::session::live::LiveSession::start(&layout, crate::storage::perms::Policy::default(), 4096, &project, "test/model", serde_json::Map::new(), None, None, None, None).unwrap();
        finished.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        finished.end(crate::session::state::State::Completed, crate::session::state::Reason::TaskComplete).unwrap();
        let ended = finished.id().to_string();
        drop(finished);
        tear(&ended);
        let (working, unread) = super::turns_still_working(&layout, None);
        assert!(working.is_empty() && unread.is_empty(), "a session that ended before its log was torn holds automatic updates back: working {working:?}, unread {unread:?}");
        let mut live = crate::session::live::LiveSession::start(&layout, crate::storage::perms::Policy::default(), 4096, &project, "test/model", serde_json::Map::new(), None, None, None, None).unwrap();
        live.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        let open = live.id().to_string();
        drop(live);
        tear(&open);
        let (_, unread) = super::turns_still_working(&layout, None);
        assert!(unread.iter().any(|why| why.contains(&open)), "the control failed: a running session whose log was torn is not counted as one that cannot be read: {unread:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_task_delegated_across_teams_records_the_team_whose_policy_let_it_through() {
        let team = |name: &str, member: &str, timeout: u64| {
            crate::agents::team::load(
                name,
                &format!(
                    "[team]\nname = \"{name}\"\nsummary = \"a team\"\n\n[[member]]\nagent = \"{member}\"\nrole = \"r\"\n\n\
                     [task_policy]\ntask_timeout_sec = {timeout}\n"
                ),
            )
            .unwrap()
        };
        let sender = team("senders", "lead", 600);
        let scanned = crate::agents::team::Installed {
            teams: vec![("receivers".into(), team("receivers", "scout", 30))],
            unread: Vec::new(),
        };
        let went = super::the_team_it_went_through(Some(sender), &scanned, "scout")
            .expect("a team the task went through");
        assert_eq!(
            (went.team.name.as_str(), went.policy.task_timeout_sec),
            ("senders", 600),
            "a task the senders' policy permitted is recorded under the assignee's team and takes its timeout"
        );
        let direct = super::the_team_it_went_through(None, &scanned, "scout").expect("the control: the assignee's team");
        assert_eq!(direct.team.name, "receivers", "the control failed");
    }

    #[test]
    fn an_operator_migration_only_reaches_its_declared_memory_under_resolute_home() {
        let root = crate::storage::scratch::root().join(format!("operator-migration-grant-{}", std::process::id()));
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "cli::team_cmd::tests::operator_migration_home_worker", "--ignored", "--nocapture"])
            .env("RESOLUTE_HOME", &home).env("OPERATOR_MIGRATION_GATE_ROOT", &root).output().unwrap();
        assert!(output.status.success(), "{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[ignore = "invoked by the operator migration parent gate with an isolated protected home"]
    fn operator_migration_home_worker() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::path::PathBuf::from(std::env::var_os("OPERATOR_MIGRATION_GATE_ROOT").unwrap());
        let layout = crate::storage::Layout::at(root.join("home"));
        let memory = crate::agents::Partitions::agent_dir(&layout, "scout");
        let sibling = crate::agents::Partitions::agent_dir(&layout, "other");
        std::fs::create_dir_all(&memory).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        std::fs::write(root.join("home/secrets.toml"), "[secrets]\nprivate = 'private'\n").unwrap();
        std::fs::set_permissions(root.join("home/secrets.toml"), std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::write(sibling.join("private"), "private").unwrap();
        let package = root.join("package");
        std::fs::create_dir_all(&package).unwrap();
        let script = package.join("migrate.sh");
        std::fs::write(&script, format!("#!/bin/sh\nprintf allowed > \"$1/updated\" || exit 10\nif cat '{}' >/dev/null 2>&1; then exit 20; fi\nif cat '{}' >/dev/null 2>&1; then exit 30; fi\n", root.join("home/secrets.toml").display(), sibling.join("private").display())).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        super::migrate_in_place(&package, "migrate.sh", &memory, &package).unwrap();
        assert_eq!(std::fs::read_to_string(memory.join("updated")).unwrap(), "allowed");
        for deadline in [std::time::Duration::ZERO, std::time::Duration::from_secs(5)] {
            let _memory = crate::sandbox::run::declare_operator_memory_for_this_call(crate::sandbox::spawn::Mount { approved_roots: Vec::new(),
                source: memory.clone(), access: crate::sandbox::spawn::Access::ReadWrite,
            });
            let mut command = std::process::Command::new(&script);
            command.arg(&memory).current_dir(&package);
            let done = crate::sandbox::run::bounded_notifying(command, deadline, std::time::Duration::from_secs(1), &crate::security::egress::Allowlist::nothing()).unwrap();
            assert_eq!(done.exit_code, Some(0), "migration deadline {deadline:?}: {}", String::from_utf8_lossy(&done.stderr));
            assert_eq!(std::fs::read_to_string(memory.join("updated")).unwrap(), "allowed");
        }
        let _ordinary = crate::sandbox::run::declare_for_this_call(vec![crate::sandbox::spawn::Mount { approved_roots: Vec::new(),
            source: memory.clone(), access: crate::sandbox::spawn::Access::ReadWrite,
        }]);
        let mut command = std::process::Command::new("/bin/sh");
        command.args(["-c", "echo escaped"]).current_dir(&package);
        assert!(crate::sandbox::run::bounded(command, std::time::Duration::from_secs(5), &crate::security::egress::Allowlist::nothing()).is_err());
    }

    #[test]
    fn a_migration_that_fails_leaves_memory_as_it_was() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!(
            "resolute-migration-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let layout = crate::storage::Layout::at(root.join("home"));
        let memory = crate::agents::Partitions::agent_dir(&layout, "scout");
        std::fs::create_dir_all(&memory).unwrap();
        std::fs::write(memory.join("note.md"), "before").unwrap();
        let package = root.join("package");
        std::fs::create_dir_all(&package).unwrap();
        let script = |name: &str, code: u8| {
            let path = package.join(name);
            std::fs::write(
                &path,
                format!("#!/bin/sh\nprintf after > \"$1/note.md\"\nexit {code}\n"),
            )
            .unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        script("fails.sh", 1);
        script("works.sh", 0);
        let aside = memory.with_file_name(".scout.before-update");

        let failed = super::run_migration(&package, "fails.sh", &layout, "scout", "1.0.0");
        assert!(
            matches!(failed, Err(super::MigrationFailed::PutBack(_))),
            "a failed migration was not reported as put back"
        );
        assert_eq!(
            std::fs::read_to_string(memory.join("note.md")).unwrap(),
            "before",
            "a migration that failed partway left memory half changed and the operator \
             was told it was untouched"
        );
        assert!(!aside.exists(), "the copy set aside was left behind");

        let worked = super::run_migration(&package, "works.sh", &layout, "scout", "1.0.0")
            .ok()
            .flatten()
            .expect("the migration that works reports what it set aside");
        assert_eq!(std::fs::read_to_string(memory.join("note.md")).unwrap(), "after");
        assert!(aside.exists(), "the copy set aside went before the new version was recorded");
        worked.discard_after_the_record();
        assert!(!aside.exists(), "the copy set aside was left behind after the version was recorded");
        let _ = std::fs::remove_dir_all(&root);
    }

    fn interrupted(tag: &str) -> (std::path::PathBuf, crate::storage::Layout, std::path::PathBuf, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!(
            "resolute-migration-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let layout = crate::storage::Layout::at(root.join("home"));
        let memory = crate::agents::Partitions::agent_dir(&layout, "scout");
        let aside = memory.with_file_name(".scout.before-update");
        std::fs::create_dir_all(&aside).unwrap();
        std::fs::write(aside.join("note.md"), "before").unwrap();
        std::fs::write(memory.with_file_name(".scout.before-update.version"), "1.0.0").unwrap();
        let package = root.join("package");
        std::fs::create_dir_all(&package).unwrap();
        let path = package.join("works.sh");
        std::fs::write(&path, "#!/bin/sh\nprintf \"%s+migrated\" \"$(cat \"$1/note.md\" 2>/dev/null)\" > \"$1/note.md\"\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        (root, layout, memory, package)
    }

    #[test]
    fn an_update_killed_while_its_script_ran_is_redone_from_the_memory_set_aside() {
        let (root, layout, memory, package) = interrupted("killed-mid-script");
        std::fs::create_dir_all(&memory).unwrap();
        std::fs::write(memory.join("note.md"), "half").unwrap();

        let ran = super::run_migration(&package, "works.sh", &layout, "scout", "1.0.0").map(|_| ()).map_err(|why| why.to_string());
        let note = std::fs::read_to_string(memory.join("note.md")).ok();
        let _ = std::fs::remove_dir_all(&root);
        assert!(ran.is_ok(), "{ran:?}");
        assert_eq!(note.as_deref(), Some("before+migrated"), "the rerun migrated the half-migrated memory, and the copy set aside is gone");
    }

    #[test]
    fn an_update_killed_while_it_put_memory_back_finds_the_memory_on_the_rerun() {
        let (root, layout, memory, package) = interrupted("killed-in-put-back");

        let ran = super::run_migration(&package, "works.sh", &layout, "scout", "1.0.0").map(|_| ()).map_err(|why| why.to_string());
        let note = std::fs::read_to_string(memory.join("note.md")).ok();
        let _ = std::fs::remove_dir_all(&root);
        assert!(ran.is_ok(), "{ran:?}");
        assert_eq!(note.as_deref(), Some("before+migrated"), "the rerun ran on no memory and the agent's memory is gone");
    }

    #[test]
    fn an_update_whose_version_marker_was_torn_keeps_the_memory_it_set_aside() {
        let (root, layout, memory, package) = interrupted("torn-marker");
        std::fs::create_dir_all(&memory).unwrap();
        std::fs::write(memory.join("note.md"), "half").unwrap();
        std::fs::write(memory.with_file_name(".scout.before-update.version"), "").unwrap();
        let aside = memory.with_file_name(".scout.before-update");

        let ran = super::run_migration(&package, "works.sh", &layout, "scout", "1.0.0").map(|_| ()).map_err(|why| why.to_string());
        let kept = std::fs::read_to_string(aside.join("note.md")).ok();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(kept.as_deref(), Some("before"), "the only copy of the memory from before the update was deleted because its version marker was empty");
        let why = ran.expect_err("the update ran over a half-migrated memory");
        assert!(why.contains("does not say which version"), "{why}");
    }

    #[test]
    fn an_install_script_the_sandbox_stopped_says_which_control_stopped_it() {
        let mut command = std::process::Command::new("/bin/sh");
        command.arg("-c").arg("kill -SYS $$; sleep 5");
        let done = crate::sandbox::run::bounded(
            command,
            std::time::Duration::from_secs(20),
            &crate::security::egress::Allowlist::default(),
        )
        .expect("spawn");
        assert_eq!(
            done.signal,
            Some(libc::SIGSYS),
            "the signal was not carried"
        );

        let message = super::script_was_killed("install.sh", &done);
        assert!(
            message.contains("install.sh"),
            "the message does not name the script: {message}"
        );
        assert!(
            message.contains("seccomp filter"),
            "an operator is not told the sandbox did it, which is the whole \
             point - the remedy for a refused syscall is nothing like the \
             remedy for an OOM kill: {message}"
        );
        assert!(
            !message.contains("was killed before it finished"),
            "the generic sentence survived beside the specific one: {message}"
        );
    }

    #[test]
    fn a_script_killed_from_outside_is_not_blamed_on_the_syscall_filter() {
        let mut command = std::process::Command::new("/bin/sh");
        command.arg("-c").arg("kill -KILL $$; sleep 5");
        let done = crate::sandbox::run::bounded(
            command,
            std::time::Duration::from_secs(20),
            &crate::security::egress::Allowlist::default(),
        )
        .expect("spawn");
        assert_eq!(
            done.signal,
            Some(libc::SIGKILL),
            "the signal was not carried"
        );

        let message = super::script_was_killed("install.sh", &done);
        assert!(
            !message.contains("seccomp"),
            "a SIGKILL from outside was reported as the syscall filter's doing, \
             which sends the operator to SECURITY.md for something that is not \
             there: {message}"
        );
        assert!(
            message.contains("terminated by signal 9") && message.contains("sender and cause are unconfirmed") && !message.contains("terminated from outside"),
            "the message does not say what was actually observed: {message}"
        );
    }

    #[test]
    fn the_operators_migration_deadline_is_what_the_script_gets() {
        assert_eq!(
            migration_timeout(Some(&crate::config::from_str_for_test(
                "[limits]\nmigration_timeout_secs = 30\n"
            ))),
            std::time::Duration::from_secs(30)
        );
        assert_eq!(
            migration_timeout(Some(&crate::config::from_str_for_test(""))),
            std::time::Duration::ZERO
        );
        assert_eq!(migration_timeout(None), std::time::Duration::ZERO);
        assert_eq!(
            migration_timeout(Some(&crate::config::from_str_for_test(
                "[limits]\nmigration_timeout_secs = 0\n"
            ))),
            std::time::Duration::from_secs(1)
        );
    }
    use super::*;

    fn tmp(tag: &str) -> std::path::PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-team-cmd-{tag}-{:?}-{}",
            std::thread::current().id(),
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        static REGISTRIES: std::sync::OnceLock<std::sync::Mutex<Vec<crate::daemon::registry::Registry>>> = std::sync::OnceLock::new();
        REGISTRIES.get_or_init(|| std::sync::Mutex::new(Vec::new())).lock().unwrap().push(crate::daemon::registry::Registry::new(dir.clone(), crate::daemon::perm::Broker::new()));
        dir
    }

    fn install_scout(home: &std::path::Path) {
        let dir = home.join("agents").join("scout");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(crate::agents::identity::MANIFEST_FILE),
            "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\n\
             persona = \"Scout validates sources before surfacing claims.\"\n\n\
             [runtime]\nmodel = \"z-ai/glm-5.2\"\n\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n",
        )
        .unwrap();
    }

    fn counted(index: &std::path::Path) -> (usize, String) {
        match crate::agents::tasks::try_load(index) {
            Ok(records) => (records.len(), String::new()),
            Err(err) => (0, format!("\n  the index did not read: {err}")),
        }
    }

    #[test]
    fn clearing_an_agents_queue_asks_first_and_empties_it_only_when_told_yes() {
        let home = tmp("messages-clear");
        install_scout(&home);
        let layout = Layout::at(home.clone());
        let limits = crate::agents::bus::QueueLimits::default();
        let mut queue = crate::agents::bus::Queue::load(&layout, "scout");
        queue.push(
            crate::agents::comms::Message { approval: None,
                from: "coo".into(),
                to: "scout".into(),
                message_type: crate::agents::comms::MessageType::Status,
                content: "hold".into(),
                priority: 0,
                platform_origin: false, sent_from_session: None,
            },
            crate::agents::wake::epoch_now(),
            &limits,
        );
        queue.save(&layout, "scout", Policy::default()).unwrap();

        let kept = clear_messages(&layout, "scout", false, &mut "no\n".as_bytes());
        assert_eq!(kept, Exit::Success.into());
        assert_eq!(crate::agents::bus::Queue::load(&layout, "scout").len(), 1, "a declined clear emptied the queue");
        let cleared = clear_messages(&layout, "scout", false, &mut "y\n".as_bytes());
        assert_eq!(cleared, Exit::Success.into());
        assert!(crate::agents::bus::Queue::load(&layout, "scout").is_empty(), "the queue was not cleared");
        assert_eq!(agent(&["messages", "scout", "--clear", "--yes"], home.clone()), Exit::Success.into());
        let _ = std::fs::remove_dir_all(&home);
    }

    struct AnOperatorWhoTakesTheirTime {
        layout: Layout,
        reached_the_queue: Option<bool>,
        answer: std::io::Cursor<Vec<u8>>,
    }

    impl std::io::Read for AnOperatorWhoTakesTheirTime {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            std::io::Read::read(&mut self.answer, buf)
        }
    }

    impl std::io::BufRead for AnOperatorWhoTakesTheirTime {
        fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
            if self.reached_the_queue.is_none() {
                let layout = self.layout.clone();
                let (sent, heard) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let _held = crate::agents::bus::queue_lock(&layout, "scout");
                    let mut queue = crate::agents::bus::Queue::load(&layout, "scout");
                    queue.push(a_message("sent while the operator was deciding"), crate::agents::wake::epoch_now(), &crate::agents::bus::QueueLimits::default());
                    queue.save(&layout, "scout", Policy::default()).unwrap();
                    let _ = sent.send(());
                });
                self.reached_the_queue = Some(heard.recv_timeout(std::time::Duration::from_secs(3)).is_ok());
            }
            self.answer.fill_buf()
        }

        fn consume(&mut self, amount: usize) {
            self.answer.consume(amount)
        }
    }

    fn a_message(content: &str) -> crate::agents::comms::Message {
        crate::agents::comms::Message { approval: None,
            from: "coo".into(),
            to: "scout".into(),
            message_type: crate::agents::comms::MessageType::Status,
            content: content.into(),
            priority: 0,
            platform_origin: false, sent_from_session: None,
        }
    }

    #[test]
    fn a_message_sent_while_the_operator_decides_is_not_held_up_or_cleared_unseen() {
        let home = tmp("messages-clear-wait");
        install_scout(&home);
        let layout = Layout::at(home.clone());
        let mut queue = crate::agents::bus::Queue::load(&layout, "scout");
        queue.push(a_message("hold"), crate::agents::wake::epoch_now(), &crate::agents::bus::QueueLimits::default());
        queue.save(&layout, "scout", Policy::default()).unwrap();

        let mut operator = AnOperatorWhoTakesTheirTime {
            layout: layout.clone(),
            reached_the_queue: None,
            answer: std::io::Cursor::new(b"y\n".to_vec()),
        };
        assert_eq!(clear_messages(&layout, "scout", false, &mut operator), Exit::Success.into());
        assert_eq!(
            operator.reached_the_queue,
            Some(true),
            "a message sent to the agent waited on the operator's answer to `messages --clear`"
        );
        let left: Vec<String> = crate::agents::bus::Queue::load(&layout, "scout")
            .messages
            .iter()
            .map(|held| held.message.content.clone())
            .collect();
        assert_eq!(
            left,
            vec!["sent while the operator was deciding".to_string()],
            "the clear removed a message the operator was never shown, or kept the one they were"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_companion_outside_the_declared_range_is_warned_about() {
        let home = tmp("companion-range");
        let layout = Layout::at(home.clone());
        for (skill, version) in [("fits", "1.2.0"), ("old", "1.0.0")] {
            let dir = home.join("skills").join(skill);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join(crate::contribution::FILE),
                format!(
                    "[skill]\nname = \"{skill}\"\nversion = \"{version}\"\nsummary = \"s\"\n\
                     when_to_use = \"w\"\nlicense = \"AGPL-3.0\"\n"
                ),
            )
            .unwrap();
        }
        install_scout(&home);
        let manifest = home
            .join("agents")
            .join("scout")
            .join(crate::agents::identity::MANIFEST_FILE);
        let mut text = std::fs::read_to_string(&manifest).unwrap();
        text.push_str(
            "\n[bundle]\ndependencies = [\"skill:fits@^1.0\", \"skill:old@>=2.0\"]\n",
        );
        std::fs::write(&manifest, text).unwrap();

        let warned = out_of_range_companions(&layout, "scout");
        assert_eq!(warned.len(), 1, "{warned:?}");
        assert!(warned.iter().any(|w| w.contains("`skill:old`")), "{warned:?}");
        assert!(!warned.iter().any(|w| w.contains("`skill:fits`")), "{warned:?}");
    }

    #[test]
    fn status_says_which_team_lists_the_agent_and_what_its_own_declaration_is() {
        let home = tmp("declared-team");
        let layout = Layout::at(home.clone());
        let manifest = "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\n\
             summary = \"s\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\npersona = \"p\"\n\n\
             [memory]\nscope = \"agent\"\n\n[schedule]\ntype = \"event-driven\"\n\n\
             [team]\nname = \"research-team\"\nreports_to = \"coo\"\npeers = [\"writer\"]\n";
        let scout = crate::agents::identity::load("scout", manifest).unwrap();
        let alone = declared_team_lines(&layout, &scout).join("\n");
        assert!(alone.contains("no installed team lists it"), "{alone}");
        assert!(alone.contains("`research-team`, which is only a label"), "{alone}");
        assert!(alone.contains("reports to:       coo"), "{alone}");
        assert!(alone.contains("peers:            writer"), "{alone}");
        install_scouts_team(&home);
        let listed = declared_team_lines(&layout, &scout).join("\n");
        assert!(listed.contains("team:             research-team"), "{listed}");
        assert!(!listed.contains("only a label"), "{listed}");
    }

    fn install_scouts_team(home: &std::path::Path) {
        let dir = home.join("teams").join("research-team");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(crate::agents::team::MANIFEST_FILE),
            "[team]\nname = \"research-team\"\nsummary = \"Competitive research\"\n\n\
             [[member]]\nagent = \"scout\"\nrole = \"researcher\"\n",
        )
        .unwrap();
    }

    fn only_task(home: &std::path::Path) -> crate::agents::tasks::TaskRecord {
        let index = Layout::at(home.to_path_buf())
            .tasks()
            .join(crate::agents::tasks::INDEX_FILE);
        let mut all = crate::agents::tasks::try_load(&index).expect("the index reads");
        assert_eq!(all.len(), 1, "{}", index_diagnosis(home, &index, all.len()));
        all.remove(0)
    }

    fn index_diagnosis(home: &std::path::Path, index: &std::path::Path, found: usize) -> String {
        let mut out = format!(
            "expected exactly one task, found {found}.\n  index: {} (exists: {})",
            index.display(),
            index.exists()
        );
        match std::fs::read_to_string(index) {
            Ok(body) => out.push_str(&format!(
                "\n  index bytes: {}\n  index body: {body:?}",
                body.len()
            )),
            Err(err) => out.push_str(&format!("\n  index unreadable: {err}")),
        }

        let sessions = home.join("sessions");
        out.push_str(&format!(
            "\n  sessions dir: {} (exists: {})",
            sessions.display(),
            sessions.exists()
        ));
        if let Ok(entries) = std::fs::read_dir(&sessions) {
            for entry in entries.flatten() {
                let log = entry.path().join("events.jsonl");
                let assigned = std::fs::read_to_string(&log)
                    .map(|b| b.matches("task_assigned").count())
                    .unwrap_or(0);
                out.push_str(&format!(
                    "\n    {} -> events.jsonl exists: {}, task_assigned records: {assigned}",
                    entry.file_name().to_string_lossy(),
                    log.exists()
                ));
            }
        }
        out
    }

    #[test]
    fn a_task_cannot_be_assigned_to_an_agent_that_is_not_installed() {
        let home = tmp("noagent");
        assert_eq!(
            task(&["assign", "scout", "Research pricing"], home),
            Exit::NotFound.into()
        );
    }

    #[test]
    fn the_operator_can_cancel_a_task_and_it_reads_as_failed() {
        let home = tmp("cancel");
        install_scout(&home);
        assert_eq!(
            task(&["assign", "scout", "Research pricing"], home.clone()),
            Exit::Success.into()
        );
        let assigned = only_task(&home);
        assert_eq!(assigned.state(&crate::events::clock::iso8601(1_577_923_200)), TaskState::Assigned);

        assert_eq!(
            task(&["cancel", &assigned.task_id], home.clone()),
            Exit::Success.into()
        );
        let canceled = only_task(&home);
        assert_eq!(canceled.success, Some(false));
        assert_eq!(canceled.result.as_deref(), Some("canceled by operator"));
        assert_eq!(canceled.state(&crate::events::clock::iso8601(1_577_923_200)), TaskState::Failed);

        assert_eq!(
            task(&["cancel", &assigned.task_id], home.clone()),
            Exit::General.into()
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_assigned_task_reaches_the_index_and_the_queries() {
        let home = tmp("assign");
        install_scout(&home);
        assert_eq!(
            task(
                &[
                    "assign",
                    "scout",
                    "Research pricing",
                    "--priority",
                    "urgent"
                ],
                home.clone()
            ),
            Exit::Success.into()
        );
        let record = only_task(&home);
        assert_eq!(record.assigner, crate::agents::team::OPERATOR);
        assert_eq!(record.assignee, "scout");
        assert_eq!(record.priority, crate::agents::tasks::Priority::Urgent);
        assert!(crate::agents::orchestration::valid_task_id(&record.task_id));

        assert_eq!(task(&["list"], home.clone()), Exit::Success.into());
        assert_eq!(
            task(&["show", &record.task_id], home.clone()),
            Exit::Success.into()
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_assignment_writes_a_real_event_into_a_real_session() {
        let home = tmp("event");
        install_scout(&home);
        assert_eq!(
            task(
                &["assign", "scout", "Research pricing", "--priority", "high"],
                home.clone()
            ),
            Exit::Success.into()
        );
        let record = only_task(&home);
        let session = record
            .assigner_session
            .as_deref()
            .expect("a task has an assigner session ref");

        let events = std::fs::read_to_string(Layout::at(home.clone()).session_events(session))
            .expect("the assigner session log");
        let line = events
            .lines()
            .find(|line| line.contains("\"task_assigned\""))
            .expect("task_assigned is in the assigner's session log");
        assert!(line.contains("\"priority\":\"high\""), "{line}");
        assert!(
            line.contains(&format!("\"task_id\":\"{}\"", record.task_id)),
            "{line}"
        );
        assert!(
            line.contains(&format!("\"session\":\"{session}\"")),
            "{line}"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_task_index_diagnosis_names_both_sides_of_the_question() {
        let home = tmp("diagnosis");
        install_scout(&home);
        assert_eq!(
            task(&["assign", "scout", "Research pricing"], home.clone()),
            Exit::Success.into()
        );
        let index = Layout::at(home.clone())
            .tasks()
            .join(crate::agents::tasks::INDEX_FILE);
        std::fs::remove_file(&index).unwrap();

        let message = super::tests::index_diagnosis(&home, &index, 0);

        assert!(message.contains("found 0"), "{message}");
        assert!(
            message.contains("exists: false"),
            "no word on the index: {message}"
        );
        assert!(
            message.contains("sessions dir"),
            "no word on the logs: {message}"
        );
        assert!(
            message.contains("task_assigned records: 1"),
            "the diagnosis cannot distinguish an unwritten record from an \
             unrebuilt index, which is the one thing it has to do: \
             {message}"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_rebuild_that_cannot_write_refuses_instead_of_reporting_no_tasks() {
        use std::os::unix::fs::PermissionsExt;
        let home = tmp("rebuild-cannot-write");
        install_scout(&home);
        assert_eq!(
            task(
                &[
                    "assign",
                    "scout",
                    "Research pricing",
                    "--priority",
                    "urgent"
                ],
                home.clone()
            ),
            Exit::Success.into()
        );
        let tasks_dir = Layout::at(home.clone()).tasks();
        let index = tasks_dir.join(crate::agents::tasks::INDEX_FILE);
        std::fs::remove_file(&index).unwrap();

        let mut perms = std::fs::metadata(&tasks_dir).unwrap().permissions();
        perms.set_mode(0o555);
        std::fs::set_permissions(&tasks_dir, perms).unwrap();
        let refused = task(&["list"], home.clone());
        let wrote_anyway = index.exists();
        let mut perms = std::fs::metadata(&tasks_dir).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&tasks_dir, perms).unwrap();

        assert!(
            !wrote_anyway,
            "the read-only directory did not stop the rebuild, so nothing was tested"
        );
        assert_ne!(
            refused,
            Exit::Success.into(),
            "a rebuild that could not write reported success, so the operator was \
             told they had no tasks while the log still held one"
        );
        assert_eq!(
            refused,
            Exit::PermissionDenied.into(),
            "the rebuild was refused because the directory's mode forbids the write, \
             and the exit code does not carry that, so one command answers the same \
             operator condition with two different codes"
        );

        std::fs::remove_file(tasks_dir.join(crate::storage::lock::lock_name_of("tasks.jsonl"))).unwrap();
        let mut perms = std::fs::metadata(&tasks_dir).unwrap().permissions();
        perms.set_mode(0o000);
        std::fs::set_permissions(&tasks_dir, perms).unwrap();
        let unclaimable = task(&["list"], home.clone());
        let mut perms = std::fs::metadata(&tasks_dir).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&tasks_dir, perms).unwrap();
        assert_eq!(
            unclaimable,
            Exit::PermissionDenied.into(),
            "a rebuild that could not claim its lock because the directory's mode \
             forbids creating one answered with a different code from the same \
             directory's mode forbidding the write"
        );

        assert_eq!(
            task(&["list"], home.clone()),
            Exit::Success.into(),
            "the rebuild stopped working when nothing was wrong with it"
        );
        assert_eq!(
            crate::agents::tasks::try_load(&index)
                .expect("the index reads")
                .len(),
            1,
            "the rebuild did not recover the task from the log"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_index_that_cannot_be_read_refuses_rather_than_reporting_no_tasks() {
        use std::os::unix::fs::PermissionsExt;
        let home = tmp("index-cannot-read");
        install_scout(&home);
        install_scouts_team(&home);
        assert_eq!(
            task(&["assign", "scout", "Research pricing"], home.clone()),
            Exit::Success.into()
        );
        let index = Layout::at(home.clone())
            .tasks()
            .join(crate::agents::tasks::INDEX_FILE);
        let id = only_task(&home).task_id;

        let mut perms = std::fs::metadata(&index).unwrap().permissions();
        perms.set_mode(0o000);
        std::fs::set_permissions(&index, perms).unwrap();
        let readable_anyway = std::fs::read_to_string(&index).is_ok();
        let listed = task(&["list"], home.clone());
        let shown = task(&["show", &id], home.clone());
        let status = agent(&["status", "scout"], home.clone());
        let canceled = task(&["cancel", &id], home.clone());
        let team_listed = team(&["tasks", "research-team"], home.clone());
        let assigned_again = task(&["assign", "scout", "Another"], home.clone());
        let mut perms = std::fs::metadata(&index).unwrap().permissions();
        perms.set_mode(0o644);
        std::fs::set_permissions(&index, perms).unwrap();

        assert!(
            !readable_anyway,
            "the index was still readable with mode 000, so nothing was tested"
        );
        assert_ne!(
            listed,
            Exit::Success.into(),
            "a listing that could not read the index reported success, so the operator \
             was told they had no tasks by a command that had failed to look"
        );
        for (what, code) in [
            ("task list", listed),
            ("task show", shown),
            ("agent status", status),
            ("task cancel", canceled),
            ("team tasks", team_listed),
            ("task assign", assigned_again),
        ] {
            assert_eq!(
                code,
                Exit::PermissionDenied.into(),
                "the index was unreadable because its mode forbids it, and {what} does \
                 not carry that in its exit code, so one operator condition is answered \
                 with more than one code depending on which command was run"
            );
        }

        assert_eq!(
            task(&["list"], home.clone()),
            Exit::Success.into(),
            "the listing stopped working when nothing was wrong with the index"
        );
        assert_eq!(
            task(&["show", &id], home.clone()),
            Exit::Success.into(),
            "the show stopped working when nothing was wrong with the index"
        );
        assert_eq!(
            agent(&["status", "scout"], home.clone()),
            Exit::Success.into(),
            "the agent status stopped working when nothing was wrong with the index"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_index_read_only_in_part_says_so_rather_than_listing_what_it_reached() {
        let home = tmp("index-part-read");
        install_scout(&home);
        install_scouts_team(&home);
        assert_eq!(
            task(&["assign", "scout", "Research pricing"], home.clone()),
            Exit::Success.into()
        );
        let index = Layout::at(home.clone())
            .tasks()
            .join(crate::agents::tasks::INDEX_FILE);
        let id = only_task(&home).task_id;
        let good = std::fs::read_to_string(&index).unwrap();
        std::fs::write(&index, format!("{good}this line is not a task record\n")).unwrap();

        let reading = crate::agents::tasks::read_for_query(&index).expect("the index opens");
        assert_eq!(
            reading.records.len(),
            1,
            "the good record stopped reading, so a partial index is being measured as a \
             failed one"
        );
        assert!(!reading.every_line_read());

        assert_ne!(
            task(&["list"], home.clone()),
            Exit::Success.into(),
            "a listing built from part of the index reported success, so a caller \
             reading the exit code takes a partial list for the whole one"
        );
        assert_ne!(
            team(&["tasks", "research-team"], home.clone()),
            Exit::Success.into(),
            "a team listing built from part of the index reported success"
        );
        assert_ne!(
            task(&["show", &id], home.clone()),
            Exit::Success.into(),
            "a show built from part of the index reported success"
        );
        assert_ne!(
            agent(&["status", "scout"], home.clone()),
            Exit::Success.into(),
            "an agent status counted its pending wakes from part of the index, so a task \
             waiting in a line that did not read is reported as not waiting at all"
        );
        assert_ne!(
            task(&["show", "t_00000000"], home.clone()),
            Exit::NotFound.into(),
            "a task absent from the part that reads was reported as absent from the \
             index, which is a claim about lines that were never read"
        );
        assert_ne!(
            task(&["list", "--expired"], home.clone()),
            Exit::Success.into(),
            "a listing that matched nothing in the part that reads reported success, so \
             an empty answer from a partial index is indistinguishable from an empty index"
        );
        assert_ne!(
            team(
                &["tasks", "research-team", "--agent", "nobody"],
                home.clone()
            ),
            Exit::Success.into(),
            "a team listing that matched nothing in the part that reads reported success"
        );

        std::fs::write(&index, &good).unwrap();
        assert_eq!(
            task(&["list"], home.clone()),
            Exit::Success.into(),
            "the listing stopped working on an index that reads whole"
        );
        assert_eq!(
            agent(&["status", "scout"], home.clone()),
            Exit::Success.into(),
            "the agent status stopped working on an index that reads whole"
        );
        assert_eq!(
            task(&["show", "t_00000000"], home.clone()),
            Exit::NotFound.into(),
            "an index that reads whole stopped being able to say a task is absent"
        );
        assert_eq!(
            team(&["tasks", "research-team"], home.clone()),
            Exit::Success.into(),
            "the team listing stopped working on an index that reads whole"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    #[ignore]
    fn the_task_index_rebuild_under_load() {
        let threads: usize = std::env::var("RESOLUTE_TASK_LOAD_THREADS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(12);
        let rounds: usize = std::env::var("RESOLUTE_TASK_LOAD_ROUNDS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(60);

        let failures = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let mut handles = Vec::new();
        for worker in 0..threads {
            let failures = failures.clone();
            handles.push(std::thread::spawn(move || {
                for round in 0..rounds {
                    let home = tmp(&format!("cleanup-{worker}-{round}"));
                    install_scout(&home);
                    let assigned = task(
                        &[
                            "assign",
                            "scout",
                            "Research pricing",
                            "--priority",
                            "urgent",
                        ],
                        home.clone(),
                    );
                    let index = Layout::at(home.clone())
                        .tasks()
                        .join(crate::agents::tasks::INDEX_FILE);

                    let (after_assign, why_assign) = counted(&index);
                    if assigned != Exit::Success.into() || after_assign != 1 {
                        failures.lock().unwrap().push(format!(
                            "ASSIGN SIDE, worker {worker} round {round}: assign exit {assigned:?}, \
                             {after_assign} in the index before any delete.{why_assign}\n{}",
                            index_diagnosis(&home, &index, after_assign)
                        ));
                        let _ = std::fs::remove_dir_all(&home);
                        continue;
                    }

                    std::fs::remove_file(&index).unwrap();
                    let listed = task(&["list"], home.clone());
                    let (after_rebuild, why_rebuild) = counted(&index);
                    if listed != Exit::Success.into() || after_rebuild != 1 {
                        failures.lock().unwrap().push(format!(
                            "REBUILD SIDE, worker {worker} round {round}: list exit {listed:?}, \
                             {after_rebuild} in the index after the rebuild.{why_rebuild}\n{}",
                            index_diagnosis(&home, &index, after_rebuild)
                        ));
                    }
                    let _ = std::fs::remove_dir_all(&home);
                }
            }));
        }
        for handle in handles {
            handle.join().expect("a worker panicked");
        }

        let failures = failures.lock().unwrap();
        assert!(
            failures.is_empty(),
            "{} of {} cycles failed. First:\n{}",
            failures.len(),
            threads * rounds,
            failures[0]
        );
        eprintln!(
            "task index: {} cycles across {threads} threads, 0 failures. A clean run BOUNDS the \
             rate, it does not clear the flake - at 1-in-1000, {} clean cycles has \
             probability {:.2}.",
            threads * rounds,
            threads * rounds,
            (1.0f64 - 0.001).powi((threads * rounds) as i32)
        );
    }

    #[test]
    fn a_session_log_that_cannot_be_read_is_named_while_readable_logs_rebuild() {
        let home = tmp("rebuildunreadable");
        install_scout(&home);
        assert_eq!(
            task(&["assign", "scout", "Research pricing"], home.clone()),
            Exit::Success.into()
        );

        let layout = Layout::at(home.clone());
        let index = layout.tasks().join(crate::agents::tasks::INDEX_FILE);
        std::fs::remove_file(&index).unwrap();

        let id = crate::cli::sessions_cmd::session_ids(&layout)
            .into_iter()
            .next()
            .expect("the assign wrote a session");
        let log = layout.session_events(&id);
        let held = std::fs::read(&log).unwrap();
        std::fs::remove_file(&log).unwrap();
        std::fs::create_dir(&log).unwrap();

        super::task_index(&layout).expect("the readable part answers despite an unreadable log");
        assert!(!index.exists(), "the lazy empty reading need not create a cache");
        assert_eq!(super::rebuild_the_task_index(&layout).unwrap(), 0);
        assert!(crate::agents::tasks::try_load(&index).unwrap().is_empty());
        let warning = std::fs::read_to_string(layout.daemon_log()).unwrap();
        assert!(warning.contains(&id) && warning.contains(&log.display().to_string()), "the skipped session was not named: {warning}");
        assert!(warning.contains("could not be read") && warning.contains("may be absent"), "the partial rebuild was not disclosed: {warning}");
        assert!(warning.contains("Repair the log") && warning.contains("resolute doctor --fix"), "the warning names no repair: {warning}");

        std::fs::remove_dir(&log).unwrap();
        std::fs::write(&log, held).unwrap();
        std::fs::remove_file(&index).unwrap();
        assert!(
            super::task_index(&layout).is_ok(),
            "the rebuild still refuses once the log can be read"
        );
        assert_eq!(only_task(&home).assignee, "scout");

        let sessions = layout.sessions();
        let saved = home.join("sessions-held");
        std::fs::remove_file(&index).unwrap();
        std::fs::rename(&sessions, &saved).unwrap();
        std::fs::write(&sessions, b"not a directory").unwrap();
        let (unlistable, _) =
            super::task_index(&layout).expect_err("the sessions were listed from a file");
        assert!(
            unlistable.contains("could not be listed"),
            "a sessions directory that cannot be listed was read as one holding no \
             sessions, which is the same answer as an empty machine: {unlistable}"
        );
        assert!(
            unlistable.contains("then run the command again"),
            "the refusal says what is wrong and not what to do about it: {unlistable}"
        );
        std::fs::remove_file(&sessions).unwrap();
        std::fs::rename(&saved, &sessions).unwrap();

        let bare = layout.session("s_nolog00001");
        std::fs::create_dir_all(&bare).unwrap();
        assert!(
            super::task_index(&layout).is_ok(),
            "a session directory with no log yet was read as one that could not be read, \
             so a session that has written nothing stops every rebuild"
        );
        assert_eq!(only_task(&home).assignee, "scout");

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_assignment_and_a_cancellation_stamp_their_events_from_the_record_not_the_clock() {
        let home = tmp("onestamp");
        let layout = Layout::at(home.clone());
        let _ = crate::storage::tree::ensure(&layout);
        let stamp = "2019-03-04T05:06:07Z";
        let assignment = crate::agents::team::TaskAssignment {
            task_id: "t_4a2b3c9d".to_string(),
            assigner: crate::agents::team::OPERATOR.to_string(),
            assignee: "scout".to_string(),
            description: "Research pricing".to_string(),
            priority: crate::agents::tasks::Priority::Normal.rank(),
            deadline: None,
        };
        let record = crate::agents::tasks::TaskRecord::assigned(&assignment, None, stamp);

        let ts_of = |session: &str, want: &str| -> String {
            crate::cli::sessions_cmd::read_events(&layout, session)
                .into_iter()
                .find(|event| event.event_type == want)
                .unwrap_or_else(|| panic!("no {want} in the log for session {session}"))
                .ts
        };

        let assigned_in =
            write_assignment_event(&layout, &None, &assignment, &record).expect("the event is written");
        assert_eq!(
            ts_of(&assigned_in, crate::agents::team::TASK_ASSIGNED_EVENT),
            stamp,
            "the log stamped the assignment from its own clock, so the index and the log \
             disagree and every rebuild reports drift on a sound index"
        );

        let completion = crate::agents::team::cancellation(&record.task_id, &record.assignee);
        let canceled_in = write_completion_event(&layout, &None, &record, &completion, stamp)
            .expect("the event is written");
        assert_eq!(
            ts_of(&canceled_in, crate::agents::team::TASK_COMPLETED_EVENT),
            stamp,
            "the log stamped the cancellation from its own clock, so the index and the log \
             disagree about when the task ended"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_sessions_a_task_is_written_to_keep_the_operators_file_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let home = tmp("taskperms");
        let layout = Layout::at(home.clone());
        let _ = crate::storage::tree::ensure(&layout);
        let stamp = crate::events::clock::now_iso8601();
        let assignment = crate::agents::team::TaskAssignment {
            task_id: "t_6c4d5e1f".to_string(),
            assigner: crate::agents::team::OPERATOR.to_string(),
            assignee: "scout".to_string(),
            description: "Research pricing".to_string(),
            priority: crate::agents::tasks::Priority::Normal.rank(),
            deadline: None,
        };
        let record = crate::agents::tasks::TaskRecord::assigned(&assignment, None, &stamp);
        let held = crate::config::from_str_for_test("file_permissions = \"0640\"\n");
        assert_eq!(
            held.get("file_permissions").and_then(|e| e.node.as_str()),
            Some("0640"),
            "the control: the configuration handed in carries the mode"
        );
        let mode_of = |session: &str| {
            std::fs::metadata(layout.session_events(session)).map(|m| m.permissions().mode() & 0o777)
        };
        let assigned_in = write_assignment_event(&layout, &Some(held.clone()), &assignment, &record).expect("the event is written");
        let completion = crate::agents::team::cancellation(&record.task_id, &record.assignee);
        let canceled_in = write_completion_event(&layout, &Some(held), &record, &completion, &stamp).expect("the event is written");
        let modes = (mode_of(&assigned_in).ok(), mode_of(&canceled_in).ok());
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(
            modes,
            (Some(0o640), Some(0o640)),
            "file_permissions = \"0640\" and the sessions an assignment and a cancellation were written to kept another mode"
        );
    }

    #[test]
    fn a_session_whose_log_cannot_be_read_holds_back_an_update_and_is_named_in_the_count() {
        let home = tmp("unreadrunning");
        let layout = Layout::at(home.clone());
        let _ = crate::storage::tree::ensure(&layout);
        let (running, unread) = sessions_still_running(&layout, "scout");
        assert!(running.is_empty() && unread.is_empty(), "the control: an empty home holds nothing back");
        std::fs::create_dir_all(layout.session_events("s-hidden")).unwrap();
        let (_, unread) = sessions_still_running(&layout, "scout");
        let said = recorded_running(&layout, "scout");
        let _ = std::fs::remove_dir_all(&home);
        assert!(
            unread.iter().any(|entry| entry.contains("s-hidden")),
            "a session whose log could not be read did not hold back the update: {unread:?}"
        );
        assert!(said.contains("s-hidden"), "the running count left the unreadable session out without a word: {said}");
    }

    #[test]
    fn a_session_whose_log_cannot_be_read_is_named_when_projects_are_found() {
        let home = tmp("unreadroots");
        let layout = Layout::at(home.clone());
        let _ = crate::storage::tree::ensure(&layout);
        let (_, unread) = project_roots(&layout);
        assert!(unread.is_empty(), "the control: an empty home has nothing unread: {unread:?}");
        std::fs::create_dir_all(layout.session_events("s-hidden")).unwrap();
        let (_, unread) = project_roots(&layout);
        let _ = std::fs::remove_dir_all(&home);
        assert!(
            unread.iter().any(|entry| entry.contains("s-hidden")),
            "the projects were found without the session whose log could not be read, and it was not named: {unread:?}"
        );
    }

    #[test]
    fn a_session_whose_log_cannot_be_read_is_named_when_metrics_are_gathered() {
        let home = tmp("unreadmetrics");
        let layout = Layout::at(home.clone());
        let _ = crate::storage::tree::ensure(&layout);
        let project = home.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let (_, unread) = metric_events_and_unread(&layout, &project);
        assert!(unread.is_empty(), "the control: an empty home has nothing unread: {unread:?}");
        reported_in(&layout, "s-hidden", &project, 1, 1);
        std::fs::remove_file(layout.session_events("s-hidden")).unwrap();
        std::fs::create_dir_all(layout.session_events("s-hidden")).unwrap();
        let (_, unread) = metric_events_and_unread(&layout, &project);
        let _ = std::fs::remove_dir_all(&home);
        assert!(
            unread.iter().any(|entry| entry.contains("s-hidden")),
            "the metrics were gathered without the session whose log could not be read, and it was not named: {unread:?}"
        );
    }

    fn reported_in(layout: &Layout, id: &str, project: &std::path::Path, seq: u64, value: i64) {
        std::fs::create_dir_all(layout.session(id)).unwrap();
        let meta = crate::session::Meta {
            session_id: id.into(), state: crate::session::State::Created,
            project_path: std::fs::canonicalize(project).unwrap().to_string_lossy().into_owned(),
            model_id: "test/model".into(), parent_session: None, last_seq: 0,
            log_version: crate::session::SESSION_LOG_VERSION, min_reader: crate::session::SESSION_LOG_VERSION,
        };
        std::fs::write(layout.session_meta(id), meta.to_json()).unwrap();
        let payload = serde_json::json!({"metric": "entries", "value": value, "reporter": "worker", "project": "ledger"});
        let event = crate::events::Event::new(0, crate::events::clock::iso8601(seq as i64), id, crate::reporting::report::EVENT_TYPE, payload.as_object().unwrap().clone());
        std::fs::write(layout.session_events(id), format!("{}\n", event.to_json())).unwrap();
    }

    #[test]
    fn a_scoreboard_recovers_only_the_reports_of_sessions_run_in_its_own_project() {
        let home = tmp("metricboundary");
        let layout = Layout::at(home.join("home"));
        let _ = crate::storage::tree::ensure(&layout);
        let ours = home.join("ours");
        let theirs = home.join("theirs");
        for project in [&ours, &theirs] {
            std::fs::create_dir_all(project.join(".resolute")).unwrap();
            std::fs::write(project.join(".resolute/project.toml"), "[project]\nname = \"ledger\"\nsummary = \"A ledger\"\n\n[[metric]]\nname = \"entries\"\nreporter = \"worker\"\ntype = \"number\"\nsummary = \"Recorded entries\"\n").unwrap();
        }
        reported_in(&layout, "s-ours", &ours, 10, 7);
        reported_in(&layout, "s-theirs", &theirs, 20, 990);
        let shown = metric_history(&layout, &ours, "ledger", false).map(|entries| entries.iter().map(|entry| entry.value.clone()).collect::<Vec<_>>());
        let repaired = metric_history(&layout, &ours, "ledger", true).map(|entries| entries.iter().map(|entry| entry.value.clone()).collect::<Vec<_>>());
        let written = std::fs::read_to_string(crate::reporting::history_file(&ours)).unwrap_or_default();
        let untouched = crate::reporting::history_file(&theirs).exists();
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(shown, Ok(vec![serde_json::json!(7)]), "the scoreboard showed what another project of the same name reported");
        assert_eq!(repaired, Ok(vec![serde_json::json!(7)]), "the repaired scoreboard took in another project's report");
        assert!(written.contains("\"value\":7"), "the control failed: the project's own report was not written back: {written}");
        assert!(!written.contains("990"), "the repair wrote another project's report into this project's history: {written}");
        assert!(!untouched, "the repair wrote into the other project");
    }

    #[test]
    fn a_session_that_carries_an_assignment_or_a_cancellation_is_closed() {
        let home = tmp("closed");
        let layout = Layout::at(home.clone());
        let _ = crate::storage::tree::ensure(&layout);
        let stamp = crate::events::clock::now_iso8601();
        let stamp = stamp.as_str();
        let assignment = crate::agents::team::TaskAssignment {
            task_id: "t_5b3c4d0e".to_string(),
            assigner: crate::agents::team::OPERATOR.to_string(),
            assignee: "scout".to_string(),
            description: "Research pricing".to_string(),
            priority: crate::agents::tasks::Priority::Normal.rank(),
            deadline: None,
        };
        let record = crate::agents::tasks::TaskRecord::assigned(&assignment, None, stamp);
        let assigned_in = write_assignment_event(&layout, &None, &assignment, &record).expect("the event is written");
        let completion = crate::agents::team::cancellation(&record.task_id, &record.assignee);
        let canceled_in = write_completion_event(&layout, &None, &record, &completion, stamp).expect("the event is written");
        let states: Vec<(String, Option<crate::session::state::State>)> = [&assigned_in, &canceled_in]
            .into_iter()
            .map(|id| (id.clone(), crate::session::Meta::read(&layout, id).map(|meta| meta.state)))
            .collect();
        let _ = std::fs::remove_dir_all(&home);
        for (id, state) in states {
            assert!(
                state.is_some_and(|state| state.is_terminal()),
                "session {id} carries a finished record and was left {state:?}, so `resolute sessions clean` holds it back as still running"
            );
        }
    }

    #[test]
    fn a_task_list_limit_that_is_not_a_number_is_refused() {
        let home = tmp("assign-unrecorded");
        install_scout(&home);
        let limited = task(&["list", "--limit", "none"], home.clone());
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(limited, Exit::General.into(), "a `--limit` that is not a number was read as the default");
    }

    #[test]
    fn deleting_the_index_loses_nothing_because_it_is_only_a_cache() {
        let home = tmp("rebuild");
        install_scout(&home);
        assert_eq!(
            task(
                &[
                    "assign",
                    "scout",
                    "Research pricing",
                    "--priority",
                    "urgent"
                ],
                home.clone()
            ),
            Exit::Success.into()
        );
        let before = only_task(&home);

        let index = Layout::at(home.clone())
            .tasks()
            .join(crate::agents::tasks::INDEX_FILE);
        std::fs::remove_file(&index).unwrap();

        assert_eq!(task(&["list"], home.clone()), Exit::Success.into());
        let after = only_task(&home);
        assert_eq!(after.task_id, before.task_id);
        assert_eq!(after.assignee, before.assignee);
        assert_eq!(after.assigner, before.assigner);
        assert_eq!(after.description, before.description);
        assert_eq!(after.priority, before.priority);
        assert_eq!(after.assigned_ts, before.assigned_ts);
        assert_eq!(after.assigner_session, before.assigner_session);
        assert_eq!(
            task(&["show", &before.task_id], home.clone()),
            Exit::Success.into()
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_cancellation_survives_a_rebuild() {
        let home = tmp("rebuildcancel");
        install_scout(&home);
        assert_eq!(
            task(&["assign", "scout", "Research pricing"], home.clone()),
            Exit::Success.into()
        );
        let assigned = only_task(&home);
        assert_eq!(
            task(&["cancel", &assigned.task_id], home.clone()),
            Exit::Success.into()
        );

        let index = Layout::at(home.clone())
            .tasks()
            .join(crate::agents::tasks::INDEX_FILE);
        std::fs::remove_file(&index).unwrap();
        assert_eq!(task(&["list"], home.clone()), Exit::Success.into());

        let after = only_task(&home);
        assert_eq!(after.success, Some(false));
        assert_eq!(after.result.as_deref(), Some("canceled by operator"));
        assert_eq!(after.state(&crate::events::clock::iso8601(1_577_923_200)), TaskState::Failed);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_rebuilt_index_still_knows_which_task_ids_are_taken() {
        let home = tmp("rebuildids");
        install_scout(&home);
        assert_eq!(
            task(&["assign", "scout", "First"], home.clone()),
            Exit::Success.into()
        );
        let first = only_task(&home);

        let index = Layout::at(home.clone())
            .tasks()
            .join(crate::agents::tasks::INDEX_FILE);
        std::fs::remove_file(&index).unwrap();

        assert_eq!(
            task(&["assign", "scout", "Second"], home.clone()),
            Exit::Success.into()
        );
        let all = crate::agents::tasks::try_load(&index).expect("the index reads");
        assert_eq!(all.len(), 2, "the first task must survive the second");
        assert!(all.iter().any(|record| record.task_id == first.task_id));
        assert!(all.iter().any(|record| record.description == "Second"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_unquoted_description_keeps_every_word_of_itself() {
        let home = tmp("words");
        install_scout(&home);
        assert_eq!(
            task(
                &[
                    "assign",
                    "scout",
                    "Research",
                    "competitor",
                    "pricing",
                    "--priority",
                    "urgent"
                ],
                home.clone()
            ),
            Exit::Success.into()
        );
        let record = only_task(&home);
        assert_eq!(record.description, "Research competitor pricing");
        assert_eq!(record.priority, crate::agents::tasks::Priority::Urgent);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_priority_that_is_not_one_of_the_four_is_refused() {
        let home = tmp("badpriority");
        install_scout(&home);
        assert_eq!(
            task(
                &[
                    "assign",
                    "scout",
                    "Research pricing",
                    "--priority",
                    "screaming"
                ],
                home.clone()
            ),
            Exit::General.into()
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_empty_install_answers_rather_than_erroring() {
        let home = tmp("empty");
        assert_eq!(agent(&["list"], home.clone()), Exit::Success.into());
        assert_eq!(team(&["list"], home.clone()), Exit::Success.into());
        assert_eq!(task(&["list"], home), Exit::Success.into());
    }

    #[test]
    fn a_named_thing_that_does_not_exist_is_not_found_not_a_generic_error() {
        let home = tmp("missing");
        assert_eq!(
            agent(&["status", "nope"], home.clone()),
            Exit::NotFound.into()
        );
        assert_eq!(team(&["show", "nope"], home.clone()), Exit::NotFound.into());
        assert_eq!(
            team(&["tasks", "nope"], home.clone()),
            Exit::NotFound.into()
        );
        assert_eq!(
            task(&["show", "t_4a2b3c9d"], home.clone()),
            Exit::NotFound.into()
        );
        assert_eq!(task(&["show", "t1"], home.clone()), Exit::General.into());
        assert_eq!(task(&["cancel", "t1"], home), Exit::General.into());
    }

    #[test]
    fn an_unknown_subcommand_fails() {
        let home = tmp("unknown");
        assert_eq!(agent(&["nonsense"], home.clone()), Exit::General.into());
        assert_eq!(team(&["nonsense"], home.clone()), Exit::General.into());
        assert_eq!(task(&["nonsense"], home), Exit::General.into());
    }

    #[test]
    fn an_update_waits_for_the_agents_running_sessions_rather_than_migrating_under_them() {
        use crate::agents::lifecycle::State;
        let home = tmp("update-drains");
        install_scout(&home);
        let layout = Layout::at(home.clone());
        assert_eq!(agent(&["activate", "scout"], home.clone()), Exit::Success.into());
        let mut running = crate::session::live::LiveSession::start(
            &layout,
            Policy::default(),
            4096,
            "/proj",
            "test/model",
            serde_json::Map::new(),
            Some("scout"),
            None,
            None,
            None,
        )
        .unwrap();
        running
            .transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated)
            .unwrap();

        assert_eq!(agent(&["update", "scout"], home.clone()), Exit::Success.into());
        assert_eq!(
            crate::agents::index::state_of(&layout, "scout").unwrap(),
            State::Updating,
            "the update was not held"
        );

        running
            .end(crate::session::state::State::Completed, crate::session::state::Reason::TaskComplete)
            .unwrap();
        land_held_updates(&layout);
        assert_eq!(crate::agents::index::state_of(&layout, "scout").unwrap(), State::Active);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_major_version_bump_runs_the_packages_migration_script() {
        use crate::agents::lifecycle::State;
        let home = tmp("migrate-run");
        install_scout(&home);
        let layout = Layout::at(home.clone());
        assert_eq!(
            agent(&["activate", "scout"], home.clone()),
            Exit::Success.into()
        );

        let dir = home.join("agents").join("scout");
        let manifest = std::fs::read_to_string(dir.join(crate::agents::identity::MANIFEST_FILE))
            .unwrap()
            .replace("version = \"1.0.0\"", "version = \"2.0.0\"");
        std::fs::write(dir.join(crate::agents::identity::MANIFEST_FILE), manifest).unwrap();
        std::fs::write(
            dir.join("migrate.sh"),
            "#!/bin/sh\nprintf 'migrated\\n' > \"$1/MIGRATED\"\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                dir.join("migrate.sh"),
                std::fs::Permissions::from_mode(0o755),
            )
            .unwrap();
        }
        let memory = crate::agents::Partitions::agent_dir(&layout, "scout");
        std::fs::create_dir_all(&memory).unwrap();

        assert_eq!(
            agent(&["update", "scout"], home.clone()),
            Exit::Success.into()
        );
        assert!(
            memory.join("MIGRATED").exists(),
            "the package's script did not run against the memory directory; {} holds {:?}",
            memory.display(),
            std::fs::read_dir(&memory).map(|d| d.flatten().count())
        );
        assert_eq!(
            crate::agents::index::state_of(&layout, "scout").unwrap(),
            State::Active
        );
        std::fs::remove_file(memory.join("MIGRATED")).unwrap();
        assert_eq!(
            agent(&["update", "scout"], home.clone()),
            Exit::Success.into()
        );
        assert!(
            !memory.join("MIGRATED").exists(),
            "the migration ran again for a version already loaded"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_update_over_a_package_it_cannot_list_does_not_skip_the_migration() {
        use crate::agents::lifecycle::State;
        use std::os::unix::fs::PermissionsExt;
        let home = tmp("migrate-unlisted");
        install_scout(&home);
        let layout = Layout::at(home.clone());
        assert_eq!(agent(&["activate", "scout"], home.clone()), Exit::Success.into());
        let dir = home.join("agents").join("scout");
        let manifest = std::fs::read_to_string(dir.join(crate::agents::identity::MANIFEST_FILE))
            .unwrap()
            .replace("version = \"1.0.0\"", "version = \"2.0.0\"");
        std::fs::write(dir.join(crate::agents::identity::MANIFEST_FILE), manifest).unwrap();
        std::fs::write(dir.join("migrate.sh"), "#!/bin/sh\nprintf 'migrated\\n' > \"$1/MIGRATED\"\n").unwrap();
        std::fs::set_permissions(dir.join("migrate.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let memory = crate::agents::Partitions::agent_dir(&layout, "scout");
        std::fs::create_dir_all(&memory).unwrap();

        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o311)).unwrap();
        let updated = agent(&["update", "scout"], home.clone());
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let state = crate::agents::index::state_of(&layout, "scout");
        let migrated = memory.join("MIGRATED").exists();
        let _ = std::fs::remove_dir_all(&home);
        assert!(
            updated == Exit::General.into() && !migrated && state.as_ref().is_ok_and(|s| *s == State::Paused),
            "an update whose package could not be listed was completed without its migration: exit {updated:?}, state {state:?}, migrated {migrated}"
        );
    }

    #[test]
    fn a_failed_migration_pauses_the_agent_and_keeps_its_memory() {
        use crate::agents::lifecycle::State;
        let home = tmp("migrate-fail");
        install_scout(&home);
        let layout = Layout::at(home.clone());
        assert_eq!(
            agent(&["activate", "scout"], home.clone()),
            Exit::Success.into()
        );

        let dir = home.join("agents").join("scout");
        let manifest = std::fs::read_to_string(dir.join(crate::agents::identity::MANIFEST_FILE))
            .unwrap()
            .replace("version = \"1.0.0\"", "version = \"2.0.0\"");
        std::fs::write(dir.join(crate::agents::identity::MANIFEST_FILE), manifest).unwrap();
        std::fs::write(dir.join("migrate.sh"), "#!/bin/sh\nexit 3\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                dir.join("migrate.sh"),
                std::fs::Permissions::from_mode(0o755),
            )
            .unwrap();
        }
        let memory = crate::agents::Partitions::agent_dir(&layout, "scout");
        std::fs::create_dir_all(&memory).unwrap();
        std::fs::write(memory.join("MEMORY.md"), "# Agent Memory\n\n- kept\n").unwrap();

        assert_eq!(
            agent(&["update", "scout"], home.clone()),
            Exit::General.into()
        );
        assert_eq!(
            crate::agents::index::state_of(&layout, "scout").unwrap(),
            State::Paused,
            "a failed update must not leave the agent in `updating`"
        );
        assert!(
            std::fs::read_to_string(memory.join("MEMORY.md"))
                .unwrap()
                .contains("kept"),
            "memory was touched by a failed migration"
        );
        assert_eq!(
            crate::agents::index::get(&layout, "scout").unwrap()
                .loaded_version
                .as_deref(),
            Some("1.0.0")
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_major_bump_with_no_script_warns_and_still_completes() {
        use crate::agents::lifecycle::State;
        let home = tmp("migrate-warn");
        install_scout(&home);
        let layout = Layout::at(home.clone());
        assert_eq!(
            agent(&["activate", "scout"], home.clone()),
            Exit::Success.into()
        );
        let dir = home.join("agents").join("scout");
        let manifest = std::fs::read_to_string(dir.join(crate::agents::identity::MANIFEST_FILE))
            .unwrap()
            .replace("version = \"1.0.0\"", "version = \"3.0.0\"");
        std::fs::write(dir.join(crate::agents::identity::MANIFEST_FILE), manifest).unwrap();

        assert_eq!(
            agent(&["update", "scout"], home.clone()),
            Exit::Success.into()
        );
        assert_eq!(
            crate::agents::index::state_of(&layout, "scout").unwrap(),
            State::Active
        );
        assert_eq!(
            crate::agents::index::get(&layout, "scout").unwrap()
                .loaded_version
                .as_deref(),
            Some("3.0.0")
        );
        let updates = std::fs::read_to_string(layout.agents().join("updates.jsonl")).unwrap();
        let landed: serde_json::Value = serde_json::from_str(updates.lines().last().unwrap()).unwrap();
        let warning = landed["warning"].as_str().expect("the landed update must retain the unverified-memory warning");
        assert!(!warning.is_empty());
        let daemon = std::fs::read_to_string(layout.daemon_log()).unwrap();
        assert!(daemon.contains(warning), "{daemon}");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_lifecycle_verb_on_an_agent_nobody_installed_is_not_found() {
        let home = tmp("lifecycle");
        for verb in ["activate", "pause", "terminate", "update"] {
            assert_eq!(
                agent(&[verb, "scout"], home.clone()),
                Exit::NotFound.into(),
                "`agent {verb}` on a missing agent"
            );
        }
        assert_eq!(agent(&["install", "scout"], home), Exit::NotFound.into());
    }

    #[test]
    fn the_lifecycle_verbs_move_the_agent_through_the_table() {
        use crate::agents::lifecycle::State;
        let home = tmp("transitions");
        install_scout(&home);
        let layout = Layout::at(home.clone());
        assert_eq!(
            crate::agents::index::state_of(&layout, "scout").unwrap(),
            State::Registered
        );
        assert!(
            !crate::agents::index::state_of(&layout, "scout")
                .unwrap()
                .armed()
        );

        assert_eq!(
            agent(&["activate", "scout"], home.clone()),
            Exit::Success.into()
        );
        assert_eq!(
            crate::agents::index::state_of(&layout, "scout").unwrap(),
            State::Active
        );
        assert!(
            crate::agents::index::state_of(&layout, "scout")
                .unwrap()
                .armed()
        );

        assert_eq!(
            agent(&["pause", "scout"], home.clone()),
            Exit::Success.into()
        );
        assert_eq!(
            crate::agents::index::state_of(&layout, "scout").unwrap(),
            State::Paused
        );
        assert!(
            !crate::agents::index::state_of(&layout, "scout")
                .unwrap()
                .armed()
        );

        assert_eq!(
            agent(&["update", "scout"], home.clone()),
            Exit::Success.into()
        );
        assert_eq!(
            crate::agents::index::state_of(&layout, "scout").unwrap(),
            State::Paused,
            "an update that succeeded must leave `updating`"
        );
        assert_eq!(
            agent(&["update", "scout"], home.clone()),
            Exit::Success.into()
        );
        assert_eq!(
            crate::agents::index::state_of(&layout, "scout").unwrap(),
            State::Paused
        );

        assert_eq!(
            agent(&["terminate", "scout"], home.clone()),
            Exit::Success.into()
        );
        assert_eq!(
            crate::agents::index::state_of(&layout, "scout").unwrap(),
            State::Terminated
        );
        assert_eq!(
            agent(&["activate", "scout"], home.clone()),
            Exit::Success.into()
        );
        assert_eq!(
            crate::agents::index::state_of(&layout, "scout").unwrap(),
            State::Active
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn uninstall_revokes_device_wakes_and_closes_only_its_open_tasks() {
        let home = tmp("uninstall-authority");
        install_scout(&home);
        let layout = Layout::at(&home);
        operator_keys_command(&home, &["add", "tablet", "--agent", "scout", "--agent", "other"], &home).unwrap();
        operator_keys_command(&home, &["add", "other", "--agent", "other"], &home).unwrap();
        let mut records = Vec::new();
        for (id, assignee, done) in [("open", "scout", false), ("done", "scout", true), ("other", "other", false)] {
            let row = serde_json::json!({"task_id": id, "assigner": "operator", "assignee": assignee, "description": "Review files", "priority": "normal", "assigned_ts": &crate::events::clock::iso8601(1_577_923_200), "completed_ts": if done {Some(crate::events::clock::iso8601(1_578_009_600))} else {None}, "success": if done {Some(true)} else {None}});
            records.push(format!("{row}\n"));
        }
        let index = layout.tasks().join(crate::agents::tasks::INDEX_FILE);
        std::fs::create_dir_all(layout.tasks()).unwrap();
        std::fs::write(&index, records.concat()).unwrap();
        assert_eq!(agent(&["uninstall", "scout"], home.clone()), Exit::Success.into());
        install_scout(&home);
        let keys: serde_json::Value = serde_json::from_slice(&std::fs::read(home.join("device_keys.json")).unwrap()).unwrap();
        assert_eq!(keys[0]["agents"], serde_json::json!(["other"]), "a replacement agent inherited a wake key");
        assert_eq!(keys[1]["agents"], serde_json::json!(["other"]));
        let tasks = crate::agents::tasks::try_load(&index).unwrap();
        assert_eq!(tasks.len(), 3);
        let open = tasks.iter().find(|row| row.task_id == "open").unwrap();
        assert_eq!(open.success, Some(false), "a replacement agent inherited an open task");
        assert!(open.result.as_deref().unwrap_or_default().contains("uninstalled"));
        assert_eq!(tasks.iter().find(|row| row.task_id == "done").unwrap().success, Some(true));
        assert!(tasks.iter().find(|row| row.task_id == "other").unwrap().completed_ts.is_none());
        let record = std::fs::read_to_string(crate::daemon::device_record::record_path(&home)).unwrap();
        assert!(record.contains("agent_uninstalled"));
        eprintln!("replacement agent: no inherited device wake or open task; other agent and completed history: retained");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn uninstall_removes_the_agent_and_keeps_its_memory() {
        let home = tmp("uninstall");
        install_scout(&home);
        let layout = Layout::at(&home);
        let memory = crate::agents::Partitions::agent_dir(&layout, "scout");
        std::fs::create_dir_all(&memory).unwrap();
        std::fs::write(memory.join("MEMORY.md"), "- [Pricing](pricing.md)").unwrap();

        assert_eq!(
            agent(&["activate", "scout"], home.clone()),
            Exit::Success.into()
        );
        assert_ne!(
            agent(&["uninstall", "scout"], home.clone()),
            Exit::Success.into(),
            "an armed agent was uninstalled out from under itself"
        );
        assert!(
            crate::agents::identity::install_dir(&layout, "scout")
                .expect("an agent directory")
                .exists(),
            "the refused uninstall removed the package anyway"
        );

        assert_eq!(
            agent(&["terminate", "scout"], home.clone()),
            Exit::Success.into()
        );
        assert_eq!(
            agent(&["uninstall", "scout"], home.clone()),
            Exit::Success.into()
        );
        assert!(
            !crate::agents::identity::install_dir(&layout, "scout")
                .expect("an agent directory")
                .exists(),
            "the package is still installed"
        );
        assert!(
            !crate::agents::identity::installed(&layout)
                .iter()
                .any(|a| a.name == "scout"),
            "`agent list` would still show it"
        );
        assert!(
            !crate::agents::index::load(&layout).unwrap().records
                .iter()
                .any(|r| r.agent == "scout"),
            "a row survived for an agent that no longer exists"
        );

        assert!(
            memory.join("MEMORY.md").exists(),
            "uninstall deleted memory"
        );

        assert_eq!(
            agent(&["uninstall", "nope"], home.clone()),
            Exit::NotFound.into()
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_four_subsystem_verbs_answer_for_an_installed_agent() {
        let home = tmp("verbs");
        install_scout(&home);
        for args in [
            vec!["access", "show", "scout"],
            vec!["messages", "scout"],
            vec!["budget", "scout"],
        ] {
            assert_eq!(
                agent(&args, home.clone()),
                Exit::Success.into(),
                "`agent {}` did not answer",
                args.join(" ")
            );
        }
        assert_eq!(
            agent(&["access", "show", "nope"], home.clone()),
            Exit::NotFound.into()
        );
        assert_eq!(
            agent(&["messages", "nope"], home.clone()),
            Exit::NotFound.into()
        );
        assert_eq!(
            agent(&["budget", "nope"], home.clone()),
            Exit::NotFound.into()
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_access_grant_is_an_overlay_and_never_touches_the_manifest() {
        let home = tmp("overlay");
        install_scout(&home);
        let layout = Layout::at(home.clone());
        let manifest = crate::agents::identity::install_dir(&layout, "scout")
            .expect("an agent directory")
            .join(crate::agents::identity::MANIFEST_FILE);
        let before = std::fs::read_to_string(&manifest).unwrap();

        assert_eq!(
            agent(
                &["access", "grant", "scout", "--projects", "/srv/work/beta"],
                home.clone()
            ),
            Exit::Success.into()
        );
        assert_eq!(
            std::fs::read_to_string(&manifest).unwrap(),
            before,
            "the grant edited the agent's manifest"
        );
        assert_eq!(
            crate::agents::index::get(&layout, "scout").unwrap()
                .overlay
                .granted_projects,
            vec!["/srv/work/beta".to_string()]
        );

        assert_eq!(
            agent(
                &["access", "revoke", "scout", "--projects", "/srv/work/beta"],
                home.clone()
            ),
            Exit::Success.into()
        );
        let overlay = crate::agents::index::get(&layout, "scout").unwrap().overlay;
        assert!(overlay.granted_projects.is_empty(), "{overlay:?}");
        assert_eq!(overlay.revoked_projects, vec!["/srv/work/beta".to_string()]);

        assert_eq!(
            agent(&["access", "grant", "scout"], home.clone()),
            Exit::General.into()
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn memory_clear_needs_the_phrase_and_stops_at_a_closed_stdin() {
        let home = tmp("memclear");
        install_scout(&home);
        let layout = Layout::at(home.clone());
        let dir = crate::agents::Partitions::agent_dir(&layout, "scout");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("MEMORY.md"), "- [Pricing](pricing.md)").unwrap();

        let _ = memory_clear_command(&layout, "scout", &[], &mut std::io::empty());
        assert!(dir.exists(), "memory was deleted without confirmation");

        let _ = memory_clear_command(&layout, "scout", &[], &mut "clear it\n".as_bytes());
        assert!(dir.exists(), "memory was deleted on an answer that is not the phrase");

        assert_eq!(
            memory_clear_command(&layout, "scout", &[], &mut format!("{CLEAR_CONFIRMATION}\n").as_bytes()),
            Exit::Success.into()
        );
        assert!(nothing_but_the_memory_lock_is_left(&dir), "the phrase itself did not clear the partition, so the refusals above say nothing");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("MEMORY.md"), "- [Pricing](pricing.md)").unwrap();

        assert_eq!(
            agent(&["memory", "clear", "scout", "--yes"], home.clone()),
            Exit::Success.into()
        );
        assert!(nothing_but_the_memory_lock_is_left(&dir), "--yes did not clear the partition");
        let _ = std::fs::remove_dir_all(&home);
    }

    fn nothing_but_the_memory_lock_is_left(dir: &std::path::Path) -> bool {
        let lock = crate::storage::lock::lock_name_of(crate::memory::INDEX_FILE);
        match std::fs::read_dir(dir) {
            Ok(listing) => listing.map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).all(|name| name == lock),
            Err(err) => err.kind() == std::io::ErrorKind::NotFound,
        }
    }

    #[test]
    fn every_declared_agent_verb_is_routed_somewhere() {
        let home = tmp("routed");
        for verb in crate::cli::subcommands("agent").iter().copied() {
            let code = agent(&[verb, "x"], home.clone());
            if verb == "search" {
                assert_eq!(
                    code,
                    Exit::Success.into(),
                    "`agent search x` fell through to the usage banner"
                );
                continue;
            }
            if verb == "assistant" {
                assert_eq!(code, Exit::Success.into(), "`agent assistant x` fell through to the usage banner");
                assert!(
                    crate::agents::identity::installed(&crate::storage::Layout::at(home.clone())).iter().any(|agent| agent.name == "x"),
                    "`agent assistant x` reported success and made no assistant"
                );
                continue;
            }
            assert_ne!(
                code,
                Exit::Success.into(),
                "`agent {verb} x` reported success having done nothing"
            );
        }
    }
    #[test]
    fn a_bad_update_line_does_not_hide_a_memory_warning() {
        let dir = warning_test_directory();
        let layout = Layout::at(&dir);
        std::fs::create_dir_all(layout.agents()).unwrap();
        std::fs::write(layout.agents().join("updates.jsonl"), "{\"agent\":\"scout\",\"status\":\"landed\",\"warning\":\"memory needs review\"}\nnot json\n").unwrap();
        let warning = latest_memory_format_warning(&layout, "scout").unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(warning.as_deref(), Some("memory needs review"));
    }

    fn warning_test_directory() -> std::path::PathBuf {
        crate::storage::scratch::root().join(format!("update-warning-{}", crate::session::live::new_id()))
    }

    #[test]
    fn a_warning_test_directory_is_owned_and_unique() {
        let first = warning_test_directory();
        let second = warning_test_directory();
        assert!(first.starts_with(crate::storage::scratch::root()), "the warning fixture is outside owned scratch storage: {}", first.display());
        assert_ne!(first, second, "two warning fixtures share a directory");
    }

    fn task_rebuild_beside_damage(broken_line: bool) {
        let home = tmp(if broken_line { "rebuild-bad-event-line" } else { "rebuild-unread-log" });
        install_scout(&home);
        assert_eq!(task(&["assign", "scout", "Review sources"], home.clone()), Exit::Success.into());
        let original = only_task(&home);
        let layout = Layout::at(&home);
        let index = layout.tasks().join(crate::agents::tasks::INDEX_FILE);
        let bad = if broken_line {
            let path = layout.session_events(original.assigner_session.as_deref().unwrap());
            let good = std::fs::read_to_string(&path).unwrap();
            std::fs::write(&path, format!("{good}not an event\n{good}")).unwrap();
            path
        } else {
            let path = layout.session_events("s_unread0001");
            std::fs::create_dir_all(&path).unwrap();
            path
        };
        let count = rebuild_the_task_index(&layout).expect("readable tasks were stopped by damaged session data");
        assert_eq!(count, 1);
        let records = crate::agents::tasks::try_load(&index).unwrap();
        assert_eq!(records[0].task_id, original.task_id);
        let notices = std::fs::read_to_string(layout.daemon_log()).unwrap();
        assert!(notices.contains(&bad.display().to_string()) && notices.contains("could not be read"), "skipped session data was not named: {notices}");
        if broken_line { assert!(notices.contains("line"), "the bad event line was not named: {notices}"); }
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn task_rebuild_keeps_readable_events_beside_a_bad_middle_line() { task_rebuild_beside_damage(true); }

    #[test]
    fn task_rebuild_keeps_readable_logs_beside_one_that_cannot_be_opened() { task_rebuild_beside_damage(false); }

}

#[cfg(test)]
mod project_history_open_boundary_tests {
    #[test]
    fn a_manifest_the_cli_cannot_read_is_said_in_one_sentence_end() {
        let root = crate::storage::scratch::root().join(format!("manifest-fault-said-{}", crate::session::live::new_id()));
        let outside = root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("project.toml"), "[project]\nname = \"elsewhere\"\n").unwrap();
        std::os::unix::fs::symlink(&outside, root.join(".resolute")).unwrap();
        let fault = super::read_project(&root).err().map(|fault| fault.message).unwrap_or_default();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(fault.contains("cannot be read"), "the control failed: a linked .resolute was read: {fault}");
        assert!(!fault.contains(".."), "the refusal ends a sentence twice: {fault}");
    }

    #[test]
    fn history_repair_keeps_the_directory_checked_before_events_are_loaded() {
        use std::os::unix::fs::PermissionsExt;
        let root=crate::storage::scratch::root().join(crate::session::live::new_id());
        let directory=root.join(".resolute");
        let outside=root.join("outside");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::set_permissions(&outside,std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(directory.join("metrics.jsonl"),b"original damaged line\n").unwrap();
        std::fs::write(outside.join("metrics.jsonl"),b"outside damaged line\n").unwrap();
        std::fs::set_permissions(outside.join("metrics.jsonl"),std::fs::Permissions::from_mode(0o644)).unwrap();
        let result=super::metric_history_with(&root,"project",true,&|| {
            std::fs::rename(&directory,root.join("held")).unwrap();
            std::os::unix::fs::symlink(&outside,&directory).unwrap();
            Vec::new()
        });
        let outside_bytes=std::fs::read(outside.join("metrics.jsonl")).unwrap();
        let outside_mode=std::fs::metadata(&outside).unwrap().permissions().mode() & 0o777;
        let file_mode=std::fs::metadata(outside.join("metrics.jsonl")).unwrap().permissions().mode() & 0o777;
        let escaped=std::fs::read_dir(&outside).unwrap().count()!=1;
        let aside=std::fs::read(root.join("held/metrics.jsonl.unread"));
        let repaired=std::fs::read(root.join("held/metrics.jsonl"));
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(outside_bytes,b"outside damaged line\n","repair followed the swapped directory");
        assert_eq!(outside_mode,0o755,"repair chmodded the outside directory");
        assert_eq!(file_mode,0o644,"repair chmodded the outside history");
        assert!(!escaped,"repair created an outside lock/aside");
        assert!(result.as_ref().is_err_and(|why| why.contains(".resolute") && why.to_lowercase().contains("link")), "the CLI swallowed the directory refusal: {result:?}");
        assert!(aside.is_err(), "a refused CLI repair created an aside");
        assert_eq!(repaired.unwrap(), b"original damaged line\n", "a refused CLI repair rewrote history");
    }


    #[test]
    fn history_repair_in_a_stable_directory_keeps_its_aside_and_replaces_history() {
        let root = crate::storage::scratch::root().join(crate::session::live::new_id());
        let directory = root.join(".resolute");
        std::fs::create_dir_all(&directory).unwrap();
        let history = directory.join("metrics.jsonl");
        std::fs::write(&history, b"original damaged line\n").unwrap();
        let entries = super::metric_history_with(&root, "project", true, &Vec::new).unwrap();
        assert!(entries.is_empty());
        assert_eq!(std::fs::read(&history).unwrap(), b"");
        assert_eq!(std::fs::read(directory.join("metrics.jsonl.unread")).unwrap(), b"original damaged line\n");
        std::fs::remove_dir_all(root).unwrap();
    }

    fn record(root: &std::path::Path, fifo: bool) -> std::thread::JoinHandle<()> {
        use std::os::unix::ffi::OsStrExt;
        std::fs::create_dir_all(root.join(".resolute")).unwrap();
        let path = crate::reporting::history_file(root);
        if !fifo {
            let outside = root.join("outside");
            std::fs::write(&outside, "").unwrap();
            std::os::unix::fs::symlink(outside, path).unwrap();
            return std::thread::spawn(|| {});
        }
        let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: the path is a nul-terminated name in this test's private scratch directory.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        std::thread::spawn(move || {
            use std::os::unix::fs::OpenOptionsExt;
            std::thread::sleep(std::time::Duration::from_millis(100));
            let _ = std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK).open(path).unwrap();
        })
    }

    #[test]
    fn a_link_is_refused_before_reading_project_history() { check(false); }

    #[test]
    fn a_pipe_is_refused_before_reading_project_history() { check(true); }

    fn check(fifo: bool) {
        {
            let root = crate::storage::scratch::root().join(crate::session::live::new_id());
            let writer = record(&root, fifo);
            let called = std::cell::Cell::new(false);
            let entries = super::metric_history_with(&root, "launch", false, &|| { called.set(true); Vec::new() });
            let refused = entries.is_err() && !called.get();
            writer.join().unwrap();
            std::fs::remove_dir_all(root).unwrap();
            assert!(refused, "project history accepted a link or pipe: fifo={fifo}");
        }
    }
}

#[cfg(test)]
mod access_grant_transaction_gate {
    use super::*;

    fn prepared() -> (std::path::PathBuf, Layout, crate::agents::identity::Agent) {
        let root = crate::storage::scratch::root().join(format!("project-grant-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let layout = Layout::at(&root);
        let manifest = r#"[agent]
name = "sample"
version = "1.0.0"
summary = "A sample worker"
license = "AGPL-3.0"
[identity]
role = "worker"
persona = "Work on the requested project."
[memory]
scope = "agent"
[schedule]
type = "event-driven"
"#;
        let agent = crate::agents::identity::load("sample", manifest).unwrap();
        crate::agents::index::install(&layout, "sample", Policy::default()).unwrap();
        (root, layout, agent)
    }

    #[test]
    fn a_forbidden_project_grant_leaves_the_overlay_unchanged() {
        let mut failures = Vec::new();
        for linked in [false, true] {
            let (root, layout, agent) = prepared();
            let forbidden = crate::agents::identity::own_folder(&layout, "other");
            std::fs::create_dir_all(&forbidden).unwrap();
            let asked = if linked {
                let alias = root.join("alias");
                std::os::unix::fs::symlink(&forbidden, &alias).unwrap();
                alias
            } else { forbidden };
            let before = std::fs::read(crate::agents::index::path(&layout)).unwrap();
            let exit = access_command(&layout, &[agent], &["grant", "sample", "--projects", asked.to_str().unwrap()]);
            let after = std::fs::read(crate::agents::index::path(&layout)).unwrap();
            if exit != Exit::General.into() || before != after { failures.push(linked); }
            std::fs::remove_dir_all(root).unwrap();
        }
        assert!(failures.is_empty(), "a refused project grant still changed its overlay; linked cases: {failures:?}");
    }

    #[test]
    fn a_grant_of_a_folder_holding_the_data_root_is_refused_with_the_words_a_wake_would_use() {
        let (root, layout, agent) = prepared();
        let asked = root.to_str().unwrap().to_string();
        let a_wake_says = crate::daemon::workspace::check_for_session(layout.root(), &asked).err().map(|refusal| refusal.told());
        let before = std::fs::read(crate::agents::index::path(&layout)).unwrap();
        let exit = access_command(&layout, std::slice::from_ref(&agent), &["grant", "sample", "--projects", &asked]);
        let after = std::fs::read(crate::agents::index::path(&layout)).unwrap();
        let refused_here = crate::daemon::workspace::check_for_a_grant(layout.root(), &asked).err().map(|refusal| refusal.told());
        let unmade = crate::daemon::workspace::check_for_a_grant(layout.root(), root.join("not made yet").to_str().unwrap());
        std::fs::remove_dir_all(root).unwrap();
        assert!(a_wake_says.as_deref().is_some_and(|said| said.contains("keeps its own data inside")), "the control failed: a wake would not refuse the data root, so the grant is not measured: {a_wake_says:?}");
        assert_eq!(exit, Exit::General.into(), "a grant of a folder holding the data root was accepted, and every wake there is refused later");
        assert_eq!(before, after, "a refused grant still changed the agent's overlay");
        assert_eq!(refused_here, a_wake_says, "the grant refusal does not use the words a wake would use");
        assert!(unmade.is_ok(), "a grant of a folder not made yet was refused, though a later wake checks it: {unmade:?}");
    }

    #[test]
    fn ordinary_and_own_folder_grants_still_commit() {
        for own in [false, true] {
            let (root, layout, agent) = prepared();
            let beside = root.with_file_name(format!("{}-work", root.file_name().unwrap().to_string_lossy()));
            let project = if own { crate::agents::identity::own_folder(&layout, "sample") } else { beside.join("project") };
            std::fs::create_dir_all(&project).unwrap();
            assert_eq!(access_command(&layout, &[agent], &["grant", "sample", "--projects", project.to_str().unwrap()]), Exit::Success.into());
            let overlay = crate::agents::index::row_of(&layout, "sample").unwrap().overlay;
            std::fs::remove_dir_all(root).unwrap();
            let _ = std::fs::remove_dir_all(&beside);
            assert!(overlay.granted_projects.contains(&project.display().to_string()));
        }
    }
}
