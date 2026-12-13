use resolute::{print, println, eprintln};
use resolute::cli::Exit;
use resolute::config;

use std::process::ExitCode;

fn cmd_run(resume: Option<&str>, args: &[&str]) -> ExitCode {
    let code = resolute::cli::agent::cmd_run(resume, args, home_root());
    let working = resolute::session::detached::background_children_still_working();
    if working > 0 {
        eprintln!(
            "{} Ctrl-C stops the wait and leaves {} detached.",
            match working {
                1 => "Waiting for the background sub-agent to finish before this run exits, so it can report; its report is taken on the parent's next turn (`resolute resume <parent>`).".to_string(),
                n => format!("Waiting for {n} background sub-agents to finish before this run exits, so each can report; their reports are taken on the parent's next turn (`resolute resume <parent>`)."),
            },
            if working == 1 { "it" } else { "them" }
        );
        resolute::session::detached::let_background_children_finish();
    }
    code
}

fn arguments() -> Result<Vec<String>, String> {
    use resolute::cli::ui::sanitize;
    let mut out = Vec::new();
    for (index, arg) in std::env::args_os().skip(1).enumerate() {
        let text = match arg.into_string() {
            Ok(text) => text,
            Err(raw) => {
                return Err(format!(
                    "argument {} is not text: `{}`. Every argument has to be \
                     valid UTF-8. If this is a file name, the file exists but \
                     its name cannot be typed here. Rename it, or point at its \
                     directory instead.",
                    index + 1,
                    sanitize::strip_control(&raw.to_string_lossy())
                ));
            }
        };
        if let Some(found) = sanitize::first_cursor_mover(&text) {
            return Err(format!(
                "argument {} carries {found}, which moves your cursor rather \
                 than naming anything. An argument is read back to you whenever \
                 something is wrong with it, so one that could redraw your \
                 terminal is refused before any command reads it. It was: `{}`",
                index + 1,
                sanitize::strip_control(&text)
            ));
        }
        out.push(text);
    }
    Ok(out)
}

fn transport_command(args: &[String]) -> ExitCode {
    if args == [resolute::security::connect_adapter::VERB] {
        return match resolute::security::connect_adapter::run_from_environment() {
            Ok(()) => ExitCode::SUCCESS,
            Err(why) => {
                std::eprintln!("{why}");
                ExitCode::FAILURE
            }
        };
    }
    if args.first().map(String::as_str) == Some(resolute::security::host_key_offer::VERB) {
        return match resolute::security::host_key_offer::record_from_environment(
            args.get(1).map(String::as_str).unwrap_or(""),
            args.get(2).map(String::as_str).unwrap_or(""),
            args.get(3).map(String::as_str).unwrap_or(""),
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(why) => {
                std::eprintln!("{why}");
                ExitCode::FAILURE
            }
        };
    }
    if args.first().map(String::as_str) == Some("__tcp") {
        return match resolute::security::tcp_shim::run_tcp_shim(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(why) => {
                std::eprintln!("{why}");
                ExitCode::FAILURE
            }
        };
    }
    if args.first().map(String::as_str) == Some("__ssh") {
        return match resolute::security::ssh_shim::run_ssh_shim(&args[1..]) {
            Ok(code) => ExitCode::from(code),
            Err(why) => {
                std::eprintln!("{why}");
                ExitCode::FAILURE
            }
        };
    }
    std::eprintln!(
        "The internal transport arguments are invalid. The operator can approve a fresh plain network call."
    );
    ExitCode::FAILURE
}

fn main() -> ExitCode {
    let transport = std::env::args_os().nth(1).is_some_and(|verb| {
        ["__connect", "__ssh-host-key", "__ssh", "__tcp"]
            .iter()
            .any(|expected| verb == *expected)
    });
    if transport {
        return match arguments() {
            Ok(args) => transport_command(&args),
            Err(_) => {
                std::eprintln!(
                    "The internal transport arguments are invalid. The operator can approve a fresh plain network call."
                );
                ExitCode::FAILURE
            }
        };
    }

    resolute::daemon::carried::take_what_was_handed();
    resolute::cli::a_reader_that_stops_reading_ends_the_command_quietly();
    let code = resolute::cli::display_redaction::display_command(main_command);
    resolute::output::command_exit_code(code)
}

fn main_command() -> ExitCode {
    let args: Vec<String> = match arguments() {
        Ok(args) => args,
        Err(message) => {
            eprintln!(
                "{}",
                resolute::cli::Message::error("resolute", &message, "")
            );
            return Exit::General.into();
        }
    };
    let raw: Vec<&str> = args.iter().map(String::as_str).collect();

    let globals = match resolute::cli::parse_globals(&raw) {
        Ok(globals) => globals,
        Err(message) => {
            eprintln!(
                "{}",
                resolute::cli::Message::error("resolute", &message, "")
            );
            return Exit::General.into();
        }
    };
    let stripped: Vec<String> = globals.rest.clone();
    let argv: Vec<&str> = stripped.iter().map(String::as_str).collect();

    if let Some(verb) = argv.first()
        && resolute::cli::asks_for_help(&argv)
    {
        return print_help(&[verb]);
    }
    let config_as_typed = globals.config.as_ref().map(|path| {
        std::path::absolute(path).unwrap_or_else(|_| std::path::PathBuf::from(path))
    });
    if let Some(path) = &globals.project
        && let Err(err) = std::env::set_current_dir(path)
    {
        eprintln!(
            "{}",
            resolute::cli::Message::error(
                "resolute --project",
                &format!("cannot use `{path}` as the project directory: {err}"),
                "Give a directory that exists and is readable.",
            )
        );
        return Exit::General.into();
    }
    if let (Some(path), Some(resolved)) = (&globals.config, &config_as_typed) {
        if !resolved.is_file() {
            eprintln!(
                "{}",
                resolute::cli::Message::error(
                    "resolute --config",
                    &format!("there is no config file at `{path}`"),
                    "Give a path to a TOML file, or drop the flag to use the layered config `resolute config show` reports.",
                )
            );
            return Exit::Config.into();
        }
        unsafe { std::env::set_var(resolute::config::load::CONFIG_OVERRIDE_VAR, resolved) };
    }
    if globals.no_color {
        unsafe { std::env::set_var(resolute::cli::ui::palette::NO_COLOR_VAR, "1") };
    }

    if let Some(verb) = argv.first()
        && let Some(message) = resolute::cli::unsupported_global(verb, &globals)
    {
        eprintln!("{message}");
        return Exit::General.into();
    }

    let uses_default_home = !matches!(argv.as_slice(),
        ["setup", "credentials", ..] | ["help", ..] | ["manual", ..] | ["version", ..]
        | ["--help"] | ["-h"] | ["--version"] | ["-V"]);
    match resolute::storage::Layout::try_of_this_operator() {
        Ok(layout) => resolute::storage::Layout::this_process_runs_on(layout.root()),
        Err(why) if uses_default_home => {
            eprintln!("{}", resolute::cli::Message::error("resolute", &why, ""));
            return Exit::Config.into();
        }
        Err(_) => {}
    }

    if let Some(command) = resolute::cli::operator_act::credential_command(&argv) {
        let allowed = if resolute::cli::operator_act::needs_a_terminal(&argv) {
            resolute::cli::operator_act::at_the_terminal(command)
        } else { resolute::cli::operator_act::outside_a_tool_tree(command) };
        if let Err(why) = allowed {
            eprintln!("{why}");
            return Exit::PermissionDenied.into();
        }
    }

    let held = match globals.quiet {
        false => None,
        true if !resolute::cli::quiet::quiet_reads(&argv) => {
            eprintln!("{}", resolute::cli::quiet::quiet_not_read(&argv));
            return Exit::General.into();
        }
        true => resolute::cli::quiet::hold_output().ok(),
    };

    let restored: Vec<&str> = {
        let mut out: Vec<&str> = Vec::new();
        if globals.json {
            out.push("--json");
        }
        out
    };
    let verbose_flag: Vec<&str> = if globals.verbose {
        vec!["--verbose"]
    } else {
        Vec::new()
    };
    let run_flags: Vec<&str> = {
        let mut out = restored.clone();
        out.extend(verbose_flag.iter().copied());
        if globals.no_color {
            out.push("--no-color");
        }
        out
    };
    fn with_globals<'a>(rest: &[&'a str], restored: &[&'a str]) -> Vec<&'a str> {
        let mut out = rest.to_vec();
        out.extend(restored.iter().copied());
        out
    }

    fn with_run_globals<'a>(rest: &[&'a str], flags: &[&'a str]) -> Vec<&'a str> {
        flags.iter().chain(rest.iter()).copied().collect()
    }

    if uses_default_home && let Some(verb) = argv.first().copied()
        && !matches!(verb, "import" | "project" | "help" | "version" | "--help" | "-h" | "--version" | "-V")
    {
        let marker = home_root().join(resolute::storage::archive::INCOMPLETE_RESTORE);
        if marker.exists() {
            let said = format!(
                "{} records a restore that did not finish, so this data root holds only part \
                 of a backup. {}",
                marker.display(),
                resolute::storage::archive::how_to_finish_the_restore_recorded_at(&marker)
            );
            if matches!(verb, "run" | "resume" | "attach" | "daemon") {
                eprintln!("error: {said} Nothing was started.");
                return Exit::General.into();
            }
            eprintln!("warning: {said}");
        }
    }

    if uses_default_home && let Some(verb) = argv.first().copied()
        && !matches!(verb, "help" | "manual" | "version" | "--help" | "-h" | "--version" | "-V")
        && resolute::cli::run_by_a_tool_in_a_sandbox(&home_root())
    {
        eprintln!("{}", resolute::cli::INSIDE_A_SANDBOX);
        return Exit::General.into();
    }

    let code = match argv.as_slice() {
        ["run", rest @ ..] => cmd_run(None, &with_run_globals(rest, &run_flags)),
        ["resume", id, rest @ ..] if !id.starts_with('-') => {
            cmd_run(Some(id), &with_run_globals(rest, &run_flags))
        }
        ["models", rest @ ..] => cmd_models(&with_globals(rest, &restored)),
        ["sessions", rest @ ..] => cmd_sessions(&with_globals(rest, &restored)),
        ["attach"] => cmd_attach_latest(false),
        ["attach", "--answers-on-stdin"] => cmd_attach_latest(true),
        ["attach", id, "--answers-on-stdin"] | ["attach", "--answers-on-stdin", id] => cmd_attach(id, true),
        ["attach", id] => cmd_attach(id, false),
        ["kill", rest @ ..] => cmd_kill(rest),
        ["end", id] => cmd_end(id),
        ["detach", id] => cmd_detach(id),
        ["session", "approve", id, decision, rest @ ..] => cmd_approve(id, decision, rest),
        ["session", "resume", id, "--this-folder"] if !id.starts_with('-') => cmd_session_resume_this_folder(id),
        ["log", flags @ .., id] if id.starts_with("s_") && !flags.is_empty() => {
            cmd_log(id, &with_globals(flags, &verbose_flag))
        }
        ["log", id, rest @ ..] => cmd_log(id, &with_globals(rest, &verbose_flag)),
        ["validate-schema", path] => cmd_validate_schema(path),
        ["config", "show"] => cmd_config_show(globals.json),
        ["config", "show", flag] if globals.json => {
            resolute::cli::json_not_printed(&format!("config show {flag}"), "`config show`")
        }
        ["config", verb, ..] if globals.json => {
            resolute::cli::json_not_printed(&format!("config {verb}"), "`config show`")
        }
        ["daemon", "status"] => cmd_daemon_status(globals.json),
        ["daemon", verb, ..] if globals.json => {
            resolute::cli::json_not_printed(&format!("daemon {verb}"), "`daemon status`")
        }
        ["mcp", "list"] => cmd_mcp_list(globals.json),
        ["mcp", "status", rest @ ..] => cmd_mcp_status(rest, globals.json),
        ["mcp", verb, ..] if globals.json => resolute::cli::json_not_printed(
            &format!("mcp {verb}"),
            "`mcp list` and `mcp status`",
        ),
        ["grants", "show" | "list", ..] if globals.json => {
            let out = resolute::cli::grants_cmd::grants_document(&settled_layout(), &argv[1..]);
            for line in &out.lines {
                match out.ok {
                    true => println!("{line}"),
                    false => eprintln!("{line}"),
                }
            }
            match out.ok {
                true => ExitCode::SUCCESS,
                false => Exit::General.into(),
            }
        }
        ["grants", verb, ..] if globals.json => resolute::cli::json_not_printed(
            &format!("grants {verb}"),
            "`grants show` and `grants list`",
        ),
        ["config", "show", "--secrets"] => cmd_config_secrets(),
        [verb] if *verb == resolute::security::door_server::VERB => {
            match resolute::security::door_server::serve_from_descriptors() {
                Ok(()) => ExitCode::SUCCESS,
                Err(why) => {
                    eprintln!("{why}");
                    ExitCode::FAILURE
                }
            }
        }
        ["daemon", "start"] => cmd_daemon_start(),
        ["daemon", "stop"] => cmd_daemon_stop(),
        ["daemon", "restart"] => cmd_daemon_restart(),
        ["config", "defaults"] => cmd_config_defaults(),
        ["config", "get", key] => resolute::cli::config_cmd::get(key),
        ["config", "set", key, "--"] => {
            let key = resolute::cli::ui::sanitize::strip_control(key);
            eprintln!("`resolute config set {key} --` gives no value after `--`, so nothing was saved. Give the value after `--`, or remove the key with `resolute config unset {key}`.");
            Exit::Config.into()
        }
        ["config", "set", key, value] | ["config", "set", key, "--", value] => resolute::cli::config_cmd::set_under(
            &config_to_write(),
            key,
            value,
            Some(&settled_layout()),
        ),
        ["config", "unset", key] => resolute::cli::config_cmd::clear_key_under(
            &config_to_write(),
            key,
            Some(&settled_layout()),
        ),
        ["setup", "systemd-check-home", home, uid] => {
            match uid.parse::<u32>().map_err(|why| why.to_string())
                .and_then(|uid| resolute::setup::systemd::upgrade_unit_home_exists(std::path::Path::new(home), uid)) {
                Ok(true) => ExitCode::SUCCESS,
                Ok(false) => Exit::General.into(),
                Err(why) => { eprintln!("{why}"); Exit::General.into() }
            }
        }
        ["setup"] => cmd_setup(None, false),
        ["setup", "--answers-on-stdin"] => cmd_setup(None, true),
        ["setup", step, "--answers-on-stdin"] | ["setup", "--answers-on-stdin", step] => cmd_setup(Some(step), true),
        ["setup", step] => cmd_setup(Some(step), false),
        ["doctor", rest @ ..] => cmd_doctor(&with_globals(rest, &restored)),
        ["rebel", "show"] => {
            print!("{}", resolute::cli::settings::rebel_posture_report());
            ExitCode::SUCCESS
        }
        ["undo", seq, rest @ ..] => cmd_undo(seq, rest),
        ["update", "check"] => cmd_update_check(),
        ["update", rest @ ..] => cmd_update(rest),
        ["config", "check"] => cmd_config_check(),
        ["canary", rest @ ..] => cmd_canary(rest, globals.json),
        ["usage", rest @ ..] => cmd_usage(&with_globals(rest, &restored)),
        ["audit", rest @ ..] => {
            let out = resolute::cli::audit_cmd::run(&settled_layout(), rest);
            for line in &out.lines {
                println!("{line}");
            }
            if out.ok {
                ExitCode::SUCCESS
            } else {
                Exit::General.into()
            }
        }
        ["version", rest @ ..] => resolute::cli::version_cmd::run(&with_globals(rest, &restored)),
        ["grants", "revoke", grant_id] => {
            match resolute::cli::grants_cmd::newest_session(&settled_layout()) {
                Some(session) => {
                    eprintln!(
                        "A grant id is a place in one session's log, and every session has its own \
                         {grant_id}, so revoke names the session: `resolute grants revoke {grant_id} \
                         --session <session-id>`. The session written to most recently is {session}. \
                         Nothing was revoked."
                    );
                    Exit::General.into()
                }
                None => {
                    eprintln!(
                        "There is no session on this machine, so there is no session grant \
                         to revoke."
                    );
                    Exit::NotFound.into()
                }
            }
        }
        ["grants", "revoke", grant_id, "--session", session_id]
        | ["grants", "revoke", "--session", session_id, grant_id] => {
            cmd_grants_revoke(grant_id, session_id)
        }
        ["grants", rest @ ..] => {
            let out = resolute::cli::grants_cmd::run(&settled_layout(), rest);
            for line in &out.lines {
                println!("{line}");
            }
            if out.ok {
                ExitCode::SUCCESS
            } else {
                Exit::General.into()
            }
        }
        ["--help"] | ["-h"] => print_help(&[]),
        ["help", rest @ ..] => print_help(rest),
        ["manual", rest @ ..] => {
            let out = resolute::cli::manual_cmd::read_the_manual(rest);
            for line in &out.lines {
                println!("{line}");
            }
            if out.ok { ExitCode::SUCCESS } else { Exit::General.into() }
        }
        ["search", rest @ ..] => {
            cmd_contribution(resolute::cli::contribution_cmd::search(rest, home_root()))
        }
        ["install", rest @ ..] => resolute::cli::contribution_cmd::install(rest, home_root()),
        ["package", rest @ ..] => resolute::cli::package_cmd::run(rest),
        ["list", rest @ ..] if globals.json => cmd_contribution(
            resolute::cli::contribution_cmd::list_json(rest, home_root()),
        ),
        ["list", rest @ ..] => {
            cmd_contribution(resolute::cli::contribution_cmd::list(rest, home_root()))
        }
        ["remove", rest @ ..] => {
            cmd_removal(resolute::cli::contribution_cmd::remove(rest, home_root()))
        }
        ["skills", rest @ ..] => {
            resolute::cli::catalog_cmd::skills(&with_globals(rest, &restored), home_root())
        }
        ["mode", rest @ ..] => {
            resolute::cli::catalog_cmd::mode(&with_globals(rest, &restored), home_root())
        }
        ["memory", rest @ ..] => {
            resolute::cli::catalog_cmd::memory(&with_globals(rest, &restored), home_root())
        }
        ["agent", rest @ ..] => {
            resolute::cli::team_cmd::agent(&with_globals(rest, &restored), home_root())
        }
        ["team", rest @ ..] => {
            resolute::cli::team_cmd::team(&with_globals(rest, &restored), home_root())
        }
        ["task", rest @ ..] => {
            resolute::cli::team_cmd::task(&with_globals(rest, &restored), home_root())
        }
        ["project", rest @ ..] => {
            resolute::cli::team_cmd::project(&with_globals(rest, &restored), home_root())
        }
        ["scoreboard", rest @ ..] => {
            resolute::cli::team_cmd::scoreboard(&with_globals(rest, &restored), home_root())
        }
        ["dashboard", rest @ ..] => cmd_dashboard(rest),
        ["devices", rest @ ..] => cmd_devices(rest),
        ["automations", rest @ ..] => cmd_automations(rest),
        ["mcp", "serve"] => cmd_mcp_serve(),
        ["mcp", "reconnect", rest @ ..] => cmd_mcp_reconnect(rest),
        ["mcp", "auth", rest @ ..] => cmd_mcp_auth(rest),
        ["mcp", "add", rest @ ..] => cmd_mcp_add(rest),
        ["mcp", "remove", rest @ ..] => cmd_mcp_remove(rest),
        ["mcp", "relay", rest @ ..] => cmd_mcp_relay(rest),
        ["mcp", "server", "token", rest @ ..] => cmd_mcp_token(rest),
        ["mcp", "server", "network", rest @ ..] => cmd_mcp_network(rest),
        ["mcp", "server", action] => cmd_mcp_server(action),
        ["cache", "clear"] => {
            let layout = settled_layout();
            let cwd = resolute::config::load::nearest_project(&std::env::current_dir().unwrap_or_default(), layout.root());
            let path = resolute::sandbox::classifier::Cache::path(&layout, &cwd);
            match resolute::sandbox::classifier::Cache::remove_file(&layout, &cwd) {
                Ok(true) => {
                    println!("Cleared {}.", path.display());
                    println!(
                        "Commands are re-classified through all six layers the next \
                         time they run; nothing about what is allowed has changed."
                    );
                    ExitCode::SUCCESS
                }
                Ok(false) => {
                    println!(
                        "No classification cache for this project ({}). Nothing to clear.",
                        path.display()
                    );
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!(
                        "error: the classification cache at {} could not be removed ({err}). \
                         It is still there, so a command it holds can keep its earlier \
                         classification. Remove it by hand, then run this again.",
                        path.display()
                    );
                    Exit::General.into()
                }
            }
        }
        ["cache", rest @ ..] => {
            said_not_a_command("cache", rest);
            eprintln!("usage: resolute cache clear");
            Exit::General.into()
        }
        ["keys", rest @ ..] => {
            resolute::cli::contribution_cmd::keys(&with_globals(rest, &restored), home_root())
        }
        ["plugins", rest @ ..] => {
            resolute::cli::plugins_cmd::run(&with_globals(rest, &restored), home_root())
        }
        ["hooks", rest @ ..] => {
            resolute::cli::hooks_cmd::run(&with_globals(rest, &restored), home_root())
        }
        ["prompt", rest @ ..] => {
            resolute::cli::prompt_cmd::run(&with_globals(rest, &restored), home_root())
        }
        ["backup", rest @ ..] => resolute::cli::backup_cmd::encrypted_backup_command(rest, settled_layout().root().to_path_buf()),
        ["export", rest @ ..] => resolute::cli::backup_cmd::export(rest, home_root()),
        ["import", rest @ ..] => resolute::cli::backup_cmd::import(rest, home_root()),
        ["config", rest @ ..] => {
            said_not_a_command("config", rest);
            eprintln!("{}", resolute::cli::config_cmd::USAGE);
            Exit::General.into()
        }
        ["mcp", rest @ ..] => {
            said_not_a_command("mcp", rest);
            eprintln!("{}", resolute::cli::mcp_cmd::USAGE);
            Exit::General.into()
        }
        ["daemon", rest @ ..] => {
            said_not_a_command("daemon", rest);
            eprintln!("usage: resolute daemon start | stop | restart | status");
            Exit::General.into()
        }
        ["--version"] | ["-V"] => {
            println!("resolute {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        [verb, ..] if !resolute::cli::known_command(verb) => {
            eprintln!(
                "{}",
                resolute::cli::Message::error(
                    "resolute",
                    &format!("`{verb}` is not a command"),
                    &nearest_command(verb),
                )
            );
            Exit::General.into()
        }
        ["session", rest @ ..] => {
            said_not_a_command("session", rest);
            let clauses = resolute::cli::help_cmd::usage_clauses("session");
            eprintln!("usage: {}", clauses[0]);
            for line in &clauses[1..] {
                eprintln!("       {line}");
            }
            Exit::General.into()
        }
        ["rebel", rest @ ..] => {
            said_not_a_command("rebel", rest);
            let clauses = resolute::cli::help_cmd::usage_clauses("rebel");
            eprintln!("usage: {}", clauses[0]);
            for line in &clauses[1..] {
                eprintln!("       {line}");
            }
            Exit::General.into()
        }
        [verb, ..] if !resolute::cli::help_cmd::usage_clauses(verb).is_empty() => {
            let clauses = resolute::cli::help_cmd::usage_clauses(verb);
            eprintln!("usage: {}", clauses[0]);
            for line in &clauses[1..] {
                eprintln!("       {line}");
            }
            Exit::General.into()
        }
        [] => {
            println!("{}", resolute::cli::help_cmd::first_steps());
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{}", resolute::cli::help_cmd::COMMANDS);
            Exit::General.into()
        }
    };
    if let Some(held) = held
        && let Some(said) = held.restore_output(code == ExitCode::SUCCESS)
    {
        eprint!("{said}");
    }
    code
}

const ANOTHER_NAME_FOR: &[(&str, &str, &str)] = &[(
    "restore",
    "backup restore",
    "brings back a copy that `resolute backup` made; an archive from another machine is read in with `resolute import`",
)];

fn nearest_command(verb: &str) -> String {
    if let Some((_, known, does)) = ANOTHER_NAME_FOR.iter().find(|(word, _, _)| *word == verb) {
        return format!(
            "This build calls that `{known}`: `resolute {known}` {does}. \
             `resolute help` lists every command."
        );
    }
    if resolute::cli::GROUPS.iter().any(|group| group.in_session.contains(&verb)) {
        return format!(
            "`{verb}` is typed inside a session, not after `resolute`: open one with `resolute run` \
             or `resolute attach` and type it there. `resolute help {verb}` says what it does."
        );
    }
    let candidates: Vec<&str> = resolute::cli::GROUPS
        .iter()
        .flat_map(|group| group.commands.iter().copied())
        .collect();
    let near = candidates
        .iter()
        .find(|known| is_near(verb, known))
        .copied();
    match near {
        Some(known) => format!("Did you mean `resolute {known}`? `resolute help` lists them all."),
        None => "`resolute help` lists every command, and `resolute help <group>` narrows it."
            .to_string(),
    }
}

fn is_near(typed: &str, known: &str) -> bool {
    let head = |word: &str| word.chars().take(3).collect::<Vec<char>>();
    let (typed_head, known_head) = (head(typed), head(known));
    if typed_head.len() == 3 && typed_head == known_head {
        return true;
    }
    let mut a: Vec<char> = typed.chars().collect();
    let mut b: Vec<char> = known.chars().collect();
    a.sort_unstable();
    b.sort_unstable();
    a == b
}

fn cmd_dashboard(args: &[&str]) -> ExitCode {
    if let Err(why) = resolute::setup::attended(true, false, std::env::var_os("RESOLUTE_TOOL_OWNER").as_deref()) {
        eprintln!("A launch link was not minted. {why} The operator must run `resolute dashboard` in their own terminal.");
        return Exit::General.into();
    }
    if !args.is_empty() {
        eprintln!("usage: resolute dashboard");
        eprintln!("Prints the address the running daemon is serving the dashboard on.");
        return Exit::General.into();
    }
    let client = match daemon_client() {
        Ok(client) => client,
        Err(code) => return code,
    };
    match resolute::cli::dashboard_cmd::ask_the_daemon(&client) {
        Ok(data) => {
            let layout = settled_layout();
            let (scheme, fingerprint) = resolute::daemon::dashboard::dashboard_scheme_and_fingerprint(&layout);
            let ssh_connection = std::env::var("SSH_CONNECTION").ok();
            let here = resolute::cli::dashboard_cmd::Here {
                ssh_connection: ssh_connection.as_deref(),
                scheme,
                fingerprint: fingerprint.as_deref(),
            };
            print!("{}", resolute::cli::dashboard_cmd::render(&data, &here));
            Exit::Success.into()
        }
        Err(message) => {
            eprintln!("{message}");
            Exit::General.into()
        }
    }
}

fn approval_on_the_device_record(home: &std::path::Path, action: &str, outcome: &str) -> Result<(), String> {
    resolute::daemon::device_record::append_an_entry(
        home,
        &resolute::daemon::device_record::Entry {
            device: "machine",
            label: "this machine",
            level: "admin",
            action,
            session_id: None,
            outcome,
            at_home: true,
        },
    )
    .map_err(|why| format!("The device was not paired: its approval could not be put on the device record ({why}), and a device nobody recorded approving is not let in. The operator must make the device record writable, then approve again."))
}

fn recorded_on_this_machine(home: &std::path::Path, action: &str) {
    let recorded = resolute::daemon::device_record::append_an_entry(
        home,
        &resolute::daemon::device_record::Entry {
            device: "machine",
            label: "this machine",
            level: "admin",
            action,
            session_id: None,
            outcome: "done",
            at_home: true,
        },
    );
    if let Err(why) = recorded {
        eprintln!("This was done, and the device record did not take it: {why}");
    }
}

fn the_administrator_password(home: &std::path::Path) -> Result<String, String> {
    if matches!(resolute::storage::presence::at(&resolute::daemon::credentials::password_path(home)), resolute::storage::presence::Presence::Absent) {
        return Err(resolute::daemon::credentials::NOT_SET.to_string());
    }
    resolute::cli::secret::read_hidden_line("User password")
        .map_err(|err| format!("The password could not be read: {err}"))
        .map(|typed| typed.unwrap_or_default().trim_end_matches(['\n', '\r']).to_string())
}

fn cmd_devices(args: &[&str]) -> ExitCode {
    let home = settled_layout().root().to_path_buf();
    let done = match args {
        ["keys", rest @ ..] => resolute::daemon::device_door::keys_command(
            &home,
            rest,
            &resolute::config::load::nearest_project(&std::env::current_dir().unwrap_or_else(|_| home.clone()), &home),
        ),
        [] | ["list"] => resolute::daemon::devices::the_devices(&home).map(|held| resolute::cli::devices_cmd::render_devices(&held)),
        ["approve", code] => (|| {
            let label = resolute::daemon::devices::label_waiting_with(&home, code)?;
            let action = format!("devices approve {label}");
            approval_on_the_device_record(&home, &action, "requested")?;
            let approved = resolute::daemon::devices::approve_code(&home, code, resolute::daemon::levels::Level::Admin);
            let _ = approval_on_the_device_record(&home, &action, if approved.is_ok() { "done" } else { "refused" });
            approved.map(|label| format!("`{label}` approved. Enter the user password on the new device.\n"))
        })(),
        ["approve", _, "--level", _] | ["level", _, _] | ["clear", _] => Err("Device PINs and levels are not supported. The operator can approve with `resolute devices approve <code>` or remove with `resolute devices revoke <id>`. Every approved device has full access after user-password sign-in.".into()),
        ["decline", "--all"] => resolute::daemon::devices::decline_waiting(&home, None).map(|declined| {
            recorded_on_this_machine(&home, "devices decline --all");
            format!("Declined {declined} waiting {}; codes void (the devices may ask again).\n", if declined == 1 { "pairing" } else { "pairings" })
        }),
        ["decline", code] => resolute::daemon::devices::decline_waiting(&home, Some(code)).map(|_| {
            recorded_on_this_machine(&home, &format!("devices decline {code}"));
            format!("Declined `{code}`; code void.\n")
        }),
        ["revoke", id] => resolute::daemon::devices::take_off(&home, id).map(|label| {
            recorded_on_this_machine(&home, &format!("devices revoke {label}"));
            format!("`{label}` removed; its open pages stop at their next request.\n")
        }),
        ["tier", ..] => Err("Device-type tiers are not supported. The operator selects low or high security for each named smart-home device in Settings > Devices.".into()),
        ["lift"] => the_administrator_password(&home)
            .and_then(|typed| resolute::daemon::credentials::check_sign_in_password(&home, &typed, "this machine"))
            .and_then(|()| resolute::daemon::devices::lift_the_lockdown(&home))
            .map(|()| {
                recorded_on_this_machine(&home, "devices lift");
                "Lockdown lifted; devices away from home can sign in.\n".to_string()
            }),
        ["home", id] => resolute::daemon::devices::set_the_home_device(&home, id).map(|label| {
            recorded_on_this_machine(&home, &format!("devices home {label}"));
            format!("Home device: `{label}` (gets questions from unattended sessions).\n")
        }),
        ["home"] => resolute::daemon::devices::set_the_home_device(&home, "").map(|_| {
            recorded_on_this_machine(&home, "devices home cleared");
            "Home device: none (unattended sessions ask this machine).\n".to_string()
        }),
        _ => {
            said_not_a_command("devices", args);
            eprintln!("usage: resolute devices [list] | approve <code> | decline <code> | decline --all | revoke <id> | home [<id>] | lift | keys add <name> --agent <agent> | keys list | keys revoke <name>");
            eprintln!("Pair: the device shows a code; approve <code>.");
            return Exit::General.into();
        }
    };
    let mut notes = Vec::new();
    if let (Ok(_), ["keys", "add", _, named @ ..]) = (&done, args) {
        notes.push("Key shown this once (stored as a hash). Put it on the device now.".to_string());
        let installed: Vec<String> = resolute::agents::identity::installed(&resolute::storage::Layout::at(&home))
            .into_iter()
            .map(|agent| agent.name)
            .collect();
        for agent in named.chunks(2).filter_map(|pair| match pair {
            ["--agent", agent] => Some(*agent),
            _ => None,
        }) {
            if !installed.iter().any(|known| known == agent) {
                notes.push(format!(
                    "No agent named `{agent}` is installed; wakes for it get unknown_agent until one is. Agents: resolute agent list"
                ));
            }
        }
    }
    match done {
        Ok(said) => {
            print!("{said}");
            let _ = std::io::Write::flush(&mut std::io::stdout());
            for note in notes {
                eprintln!("{note}");
            }
            Exit::Success.into()
        }
        Err(why) => {
            eprintln!("{why}");
            Exit::General.into()
        }
    }
}

fn automations_usage() {
    eprintln!("usage: resolute automations [list]");
    eprintln!("       resolute automations show <id>");
    eprintln!("       resolute automations enable <id> | disable <id>");
    eprintln!("       resolute automations remove <id>");
    eprintln!("       resolute automations runs [<id>] [--limit N]");
    eprintln!(
        "An automation runs unattended on a schedule the daemon keeps. These read \
         and change what is scheduled; the dashboard's Automations panel writes them."
    );
}

fn automation_id(raw: &str) -> Result<i64, ExitCode> {
    match raw.parse::<i64>() {
        Ok(id) if id > 0 => Ok(id),
        _ => {
            eprintln!(
                "`{raw}` is not an automation number. `resolute automations` lists \
                 them with their numbers."
            );
            Err(Exit::General.into())
        }
    }
}

type AutomationRender = fn(&serde_json::Value) -> String;

fn cmd_automations(args: &[&str]) -> ExitCode {
    use resolute::cli::automations_cmd as auto;

    let (action, held, render): (
        &str,
        serde_json::Map<String, serde_json::Value>,
        AutomationRender,
    ) = match args {
        [] | ["list"] => (
            "list",
            serde_json::Map::new(),
            auto::render_the_listing as AutomationRender,
        ),
        ["show", id] => match automation_id(id) {
            Ok(id) => ("get", auto::by_id(id), auto::render_one as AutomationRender),
            Err(code) => return code,
        },
        ["enable", id] => match automation_id(id) {
            Ok(id) => (
                "enable",
                auto::enabling(id, true),
                auto::render_one as AutomationRender,
            ),
            Err(code) => return code,
        },
        ["disable", id] => match automation_id(id) {
            Ok(id) => (
                "enable",
                auto::enabling(id, false),
                auto::render_one as AutomationRender,
            ),
            Err(code) => return code,
        },
        ["remove", id] => match automation_id(id) {
            Ok(id) => (
                "delete",
                auto::by_id(id),
                auto::render_removed as AutomationRender,
            ),
            Err(code) => return code,
        },
        ["runs", rest @ ..] => match auto::runs_args(rest) {
            Ok(args) => ("runs", args, auto::render_runs as AutomationRender),
            Err(message) => {
                eprintln!("{message}");
                return Exit::General.into();
            }
        },
        _ => {
            said_not_a_command("automations", args);
            automations_usage();
            return Exit::General.into();
        }
    };

    let client = match daemon_client() {
        Ok(client) => client,
        Err(code) => return code,
    };
    match auto::ask_the_store(&client, action, held) {
        Ok(data) => {
            print!("{}", render(&data));
            match data["mode_unreadable"].as_bool().unwrap_or(false) {
                true => Exit::General.into(),
                false => Exit::Success.into(),
            }
        }
        Err(message) => {
            eprintln!("{message}");
            match message.starts_with(resolute::storage::automations::NOT_FOUND_LEAD) {
                true => Exit::NotFound.into(),
                false => Exit::General.into(),
            }
        }
    }
}

fn daemon_client() -> Result<std::sync::Arc<resolute::cli::client::Client>, ExitCode> {
    let layout = settled_layout();
    match resolute::cli::client::Client::connect(&layout.socket()) {
        Ok(client) => Ok(std::sync::Arc::new(client)),
        Err(message) => {
            eprintln!("{message}");
            Err(Exit::General.into())
        }
    }
}

fn cmd_validate_schema(path: &str) -> ExitCode {
    if let Err(message) =
        resolute::cli::require_regular_file(std::path::Path::new(path), "event log")
    {
        eprintln!("{message} Give the path to a session's `events.jsonl`.");
        return Exit::General.into();
    }
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) => {
            eprintln!("Cannot read {path}: {err}");
            return Exit::General.into();
        }
    };

    let mut checked = 0usize;
    let mut failures = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        checked += 1;
        let event = match resolute::events::Event::from_json(line) {
            Ok(event) => event,
            Err(err) => {
                failures.push(format!(
                    "line {}: not a valid event envelope: {err}",
                    index + 1
                ));
                continue;
            }
        };
        if let Err(err) = resolute::events::validate(&event) {
            failures.push(format!("line {} (seq {}): {err}", index + 1, event.seq));
        }
    }

    if checked == 0 {
        eprintln!("{path} contains no events.");
        return Exit::General.into();
    }
    if failures.is_empty() {
        println!(
            "{checked} events validated against the {} declared event types. All valid.",
            resolute::events::schema::EVENT_TYPES.len()
        );
        return ExitCode::SUCCESS;
    }
    eprintln!("{} of {checked} events failed validation:", failures.len());
    for failure in &failures {
        eprintln!("  {failure}");
    }
    Exit::General.into()
}

fn attach_client() -> Result<std::sync::Arc<resolute::cli::client::Client>, ExitCode> {
    let layout = settled_layout();
    let stopped = matches!(
        resolute::daemon::pidfile::daemon_at(&layout.pid()),
        resolute::daemon::pidfile::Daemon::NotRunning
    );
    match resolute::cli::client::Client::connect_if_running(&layout.socket()) {
        Ok(Some(client)) => {
            if let Err(message) = client.check_version(env!("CARGO_PKG_VERSION")) {
                eprintln!("{message}");
                return Err(Exit::General.into());
            }
            Ok(std::sync::Arc::new(client))
        }
        Ok(None) if stopped => {
            eprintln!(
                "No daemon is running, so there is no live session to attach to. A session the daemon \
                 held when it stopped is detached: `resolute sessions` lists it and `resolute resume <id>` \
                 picks it up; `resolute run` starts a new one."
            );
            Err(Exit::General.into())
        }
        _ => daemon_client(),
    }
}

fn cmd_attach_latest(answers_on_stdin: bool) -> ExitCode {
    let here = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let cwd = config::load::nearest_project(&here, &home_root());
    let client = match attach_client() {
        Ok(client) => client,
        Err(code) => return code,
    };
    match latest_session(&client, &cwd) {
        Err(why) => {
            eprintln!("The daemon did not say which session is the latest here, so none was attached: {why}");
            Exit::General.into()
        }
        Ok(Some(id)) => cmd_attach(&id, answers_on_stdin),
        Ok(None) => {
            eprintln!(
                "No live session for {}. Start one with `resolute run`, or name a session: \
                 `resolute attach <id>`.",
                cwd.display()
            );
            Exit::General.into()
        }
    }
}

fn latest_session(
    client: &std::sync::Arc<resolute::cli::client::Client>,
    cwd: &std::path::Path,
) -> Result<Option<String>, String> {
    client.request(
        &resolute::daemon::protocol::ClientMessage::Latest {
            project_path: cwd.display().to_string(),
        },
        |frame| match frame {
            resolute::daemon::protocol::ServerMessage::Reply { data } => {
                Some(Ok(data["session_id"].as_str().map(str::to_string)))
            }
            resolute::daemon::protocol::ServerMessage::Error { message } => Some(Err(message.clone())),
            _ => None,
        },
    )
}

fn cmd_attach(id: &str, answers_on_stdin: bool) -> ExitCode {
    use std::os::fd::AsRawFd;

    let client = match attach_client() {
        Ok(client) => client,
        Err(code) => return code,
    };
    let stdin = std::io::stdin();
    let _raw = resolute::cli::ui::term::RawMode::enable(stdin.as_raw_fd());
    let size = resolute::cli::ui::term::Size::current();
    let mut stdout = std::io::stdout();
    let typed = resolute::cli::ui::term::Tty::of_fd(stdin.as_raw_fd()).is_interactive();

    match resolute::cli::client::attach(
        std::sync::Arc::clone(&client),
        id,
        (stdin, typed),
        &mut stdout,
        (size.width as u16, size.height as u16),
        answers_on_stdin,
    ) {
        Ok(closing) => {
            drop(_raw);
            println!();
            if closing.left_by_this_terminal() {
                println!("{}", resolute::cli::client::disconnect_notice(id));
            } else {
                println!("  {}", closing.reason);
            }
            if let Some(agent) = resolute::daemon::registry::switching_to(&closing.reason) {
                return resolute::cli::agent::switch_this_terminal(&client, &home_root(), agent, answers_on_stdin);
            }
            closing.terminal_exit()
        }
        Err(message) => {
            drop(_raw);
            eprintln!(
                "{}",
                resolute::cli::Message::error("resolute attach", &message, "")
            );
            refused_for_a_session(id)
        }
    }
}

fn cmd_kill(args: &[&str]) -> ExitCode {
    let mut id: Option<&str> = None;
    let mut force = false;
    let mut reason: Option<String> = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match *arg {
            "--force" => force = true,
            "--reason" => match args.next() {
                Some(text) if !text.trim().is_empty() => reason = Some(text.to_string()),
                _ => {
                    eprintln!(
                        "{}",
                        resolute::cli::Message::error(
                            "resolute kill",
                            "`--reason` needs the reason after it",
                            "For example: resolute kill <id> --reason \"it was looping\"",
                        )
                    );
                    return Exit::General.into();
                }
            },
            other if other.starts_with('-') => {
                eprintln!(
                    "{}",
                    resolute::cli::Message::error(
                        "resolute kill",
                        &format!("`resolute kill` does not take `{other}`"),
                        "It takes a session id, `--force` and `--reason <text>`.",
                    )
                );
                return Exit::General.into();
            }
            other if id.is_none() => id = Some(other),
            other => {
                eprintln!(
                    "{}",
                    resolute::cli::Message::error(
                        "resolute kill",
                        &format!("`resolute kill` takes one session id (got an extra `{other}`)"),
                        "",
                    )
                );
                return Exit::General.into();
            }
        }
    }
    let Some(id) = id else {
        eprintln!(
            "{}",
            resolute::cli::Message::error(
                "resolute kill",
                "no session id was given",
                "Run `resolute sessions` to see the ids, then `resolute kill <id>`.",
            )
        );
        return Exit::General.into();
    };
    let client = match daemon_client() {
        Ok(client) => client,
        Err(code) => return code,
    };
    match client.request(
        &resolute::daemon::protocol::ClientMessage::Kill {
            session_id: id.to_string(),
            force,
            reason,
        },
        |frame| match frame {
            resolute::daemon::protocol::ServerMessage::Reply { data } => Some(Ok(data
                .get("abandoned_from")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string))),
            _ => None,
        },
    ) {
        Ok(abandoned_from) => {
            match abandoned_from {
                Some(was) => println!(
                    "Session {id} was {was} and is now killed. It was abandoned without being \
                     resumed, so nothing it had left to do was run."
                ),
                None => println!("Session {id} killed."),
            }
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!(
                "{}",
                resolute::cli::Message::error("resolute kill", &message, "")
            );
            refused_for_a_session(id)
        }
    }
}

fn print_help(args: &[&str]) -> ExitCode {
    let out = resolute::cli::help_cmd::run(args);
    for line in &out.lines {
        println!("{line}");
    }
    if out.ok {
        ExitCode::SUCCESS
    } else {
        Exit::General.into()
    }
}

fn cmd_end(id: &str) -> ExitCode {
    session_control(
        id,
        resolute::daemon::protocol::ClientMessage::End {
            session_id: id.to_string(),
        },
        "resolute end",
        |data| match data.get("closing").and_then(serde_json::Value::as_str) {
            Some("immediately") => {
                format!(
                    "Session {id} closed. It was waiting for you, so there was no turn to finish."
                )
            }
            Some("withdrawn") => {
                format!("Session {id} was still waiting for a place, so it was withdrawn before it ran anything.")
            }
            _ => format!("Session {id} is closing at its next turn boundary."),
        },
    )
}

fn cmd_grants_revoke(grant_id: &str, session_id: &str) -> ExitCode {
    if matches!(resolute::cli::client::Client::connect_if_running(&settled_layout().socket()), Ok(None)) {
        eprintln!(
            "No daemon is running, so nothing holds grant {grant_id} of session {session_id}: \
             every live session runs in the daemon, and session grants do not carry over a \
             resume. Nothing was revoked."
        );
        return Exit::General.into();
    }
    session_control(
        session_id,
        resolute::daemon::protocol::ClientMessage::GrantRevoke {
            session_id: session_id.to_string(),
            grant_id: grant_id.to_string(),
        },
        "resolute grants revoke",
        |_| {
            format!(
                "Grant {grant_id} was revoked in session {session_id}. The agent is asked again \
                 the next time it uses that tool."
            )
        },
    )
}

fn cmd_detach(id: &str) -> ExitCode {
    session_control(
        id,
        resolute::daemon::protocol::ClientMessage::Detach {
            session_id: id.to_string(),
        },
        "resolute detach",
        |data| match data["reason"].as_str() {
            Some(resolute::daemon::conn::NO_TERMINAL) => format!(
                "Session {id} had no terminal attached, so nothing changed: it goes on in the \
                 daemon as it was. `resolute attach {id}` joins it."
            ),
            _ => format!("Session {id} detached. `resolute attach {id}` joins it again."),
        },
    )
}

fn refused_for_a_session(id: &str) -> ExitCode {
    match std::fs::metadata(settled_layout().session(id)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Exit::NotFound.into(),
        _ => Exit::General.into(),
    }
}

fn session_control(
    id: &str,
    message: resolute::daemon::protocol::ClientMessage,
    command: &str,
    said: impl Fn(&serde_json::Value) -> String,
) -> ExitCode {
    let client = match daemon_client() {
        Ok(client) => client,
        Err(code) => return code,
    };
    match client.request(&message, |frame| match frame {
        resolute::daemon::protocol::ServerMessage::Reply { data } => Some(Ok(data.clone())),
        resolute::daemon::protocol::ServerMessage::Closed { state, reason, .. } => {
            Some(Ok(serde_json::json!({"state": state, "reason": reason})))
        }
        _ => None,
    }) {
        Ok(data) => {
            println!("{}", said(&data));
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{}", resolute::cli::Message::error(command, &message, ""));
            refused_for_a_session(id)
        }
    }
}

fn cmd_approve(id: &str, decision: &str, rest: &[&str]) -> ExitCode {
    let Some(answer) = resolute::daemon::protocol::Answer::parse(decision) else {
        eprintln!("`{decision}` is not a decision. The operator must choose yes (this call), no, session, always (only for a named folder), or folder (the offered folder for this session).");
        return Exit::General.into();
    };
    let (call_id, reason) = match resolute::cli::session::approval_words(rest) {
        Ok(parsed) => parsed,
        Err(message) => {
            eprintln!("{message}");
            return Exit::General.into();
        }
    };
    let call_id = call_id.as_deref();
    let client = match daemon_client() {
        Ok(client) => client,
        Err(code) => return code,
    };

    let status = match client.request(
        &resolute::daemon::protocol::ClientMessage::Status {
            session_id: id.to_string(),
        },
        |frame| match frame {
            resolute::daemon::protocol::ServerMessage::Reply { data } => Some(Ok(data.clone())),
            _ => None,
        },
    ) {
        Ok(status) => status,
        Err(message) => {
            eprintln!("{message}");
            return Exit::General.into();
        }
    };

    let call_id = match call_id {
        Some(call_id) => call_id.to_string(),
        None => match status["pending_call_id"].as_str() {
            Some(call_id) => call_id.to_string(),
            None => {
                eprintln!("Session {id} has no pending permission request.");
                return Exit::General.into();
            }
        },
    };

    if status["pending_call_id"].as_str() == Some(call_id.as_str())
        && let Some(facts) = status["pending_facts"].as_array()
    {
        println!("Answering this request:");
        for line in facts.iter().filter_map(|line| line.as_str()) {
            println!("  {line}");
        }
        println!();
    }

    let waiver = status["pending_kind"].as_str() == Some(resolute::cli::ui::permission::WAIVER_KIND);
    let typed = if !waiver && status["pending_needs_user_password"] == serde_json::json!(true) && answer != resolute::daemon::protocol::Answer::Deny {
        match resolute::cli::secret::read_hidden_line("Re-enter the user password to approve the exact command shown") {
            Ok(password) => password,
            Err(why) => { eprintln!("The user password could not be read: {why}. The operator can answer from a signed-in dashboard."); return Exit::General.into(); }
        }
    } else if (waiver || status["pending_confirm"] == serde_json::json!(true))
        && answer != resolute::daemon::protocol::Answer::Deny
    {
        match waiver {
            true => println!(
                "Type {tool} to lift the syscall filter for {tool} for the rest of this session.",
                tool = status["pending_tool"].as_str().unwrap_or("the tool's name")
            ),
            false => println!("{}", resolute::sandbox::catastrophic::CONFIRM_INSTRUCTION),
        }
        let mut line = String::new();
        if std::io::stdin().read_line(&mut line).is_err() {
            eprintln!("Nothing was typed, so the command was not confirmed.");
            return Exit::General.into();
        }
        Some(line.trim().to_string())
    } else {
        None
    };

    match client.request(
        &resolute::daemon::protocol::ClientMessage::PermDecide {
            session_id: id.to_string(),
            call_id: call_id.clone(),
            answer,
            typed,
            reason,
        },
        |frame| match frame {
            resolute::daemon::protocol::ServerMessage::Reply { .. } => Some(Ok(())),
            _ => None,
        },
    ) {
        Ok(()) => {
            println!("Session {id}: {} recorded.", answer.as_str());
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{message}");
            Exit::General.into()
        }
    }
}

fn cmd_session_resume_this_folder(id: &str) -> ExitCode {
    let layout = settled_layout();
    match resolute::session::live::accept_the_folder_it_is_in(&layout, resolute::storage::perms::Policy::configured_for_operator(), id) {
        Ok(said) => {
            println!("{said}");
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("{why}");
            Exit::General.into()
        }
    }
}

fn cmd_sessions_accept(args: &[&str]) -> ExitCode {
    let [id] = args else {
        eprintln!("usage: resolute sessions accept <session-id>");
        return Exit::General.into();
    };
    let layout = settled_layout();
    match resolute::storage::presence::at(&layout.session(id)) {
        resolute::storage::presence::Presence::Absent => {
            eprintln!("There is no session {id}. `resolute sessions` lists them.");
            return Exit::NotFound.into();
        }
        resolute::storage::presence::Presence::Unexaminable(err) => {
            eprintln!("{} could not be examined: {err}. Whether the session exists cannot be answered until it can be read.", layout.session(id).display());
            return Exit::PermissionDenied.into();
        }
        _ => {}
    }
    if resolute::daemon::pidfile::read_live_pid(&layout.pid()).is_some()
        || resolute::session::live::running_in_another_process(&layout, Default::default(), id).is_some()
    {
        eprintln!("Stop the session writer and daemon before accepting imported history. Manual: Imported session history.");
        return Exit::General.into();
    }
    let events = layout.session_events(id);
    let fingerprint = match resolute::events::chain::imported_fingerprint(&events) {
        Ok(hash) => hash,
        Err(why) => { eprintln!("{why} Review a complete trusted copy and retry after its files can be read and written. Manual: Imported session history."); return Exit::General.into(); }
    };
    let confirmation = format!("accept {id} {fingerprint}");
    eprintln!("This accepts all existing events as reviewed imported history. It does not prove their original author. Review them with `resolute log {id}` first.\nType exactly: {confirmation}");
    let mut typed = String::new();
    if std::io::stdin().read_line(&mut typed).is_err() || typed.trim() != confirmation {
        eprintln!("The history was not accepted. Review it and type the full confirmation to proceed. Manual: Imported session history.");
        return Exit::General.into();
    }
    match resolute::events::chain::accept_imported(&events, &fingerprint, Default::default()) {
        Ok(verdict) if verdict.holds() => { println!("{}", verdict.sentence()); ExitCode::SUCCESS }
        Ok(verdict) => { eprintln!("{}", verdict.sentence()); Exit::General.into() }
        Err(why) => { eprintln!("{why} Review a complete trusted copy and retry after its files can be read and written. Manual: Imported session history."); Exit::General.into() }
    }
}

fn cmd_sessions_verify(args: &[&str]) -> ExitCode {
    if let Some(flag) = args.iter().find(|a| a.starts_with('-')) {
        eprintln!("unexpected argument `{flag}`\nusage: resolute sessions verify <session-id>");
        return Exit::General.into();
    }
    let named: Vec<&&str> = args.iter().filter(|a| !a.starts_with('-')).collect();
    let [id] = named.as_slice() else {
        eprintln!(
            "usage: resolute sessions verify <session-id>\n\
             One session at a time. `resolute sessions` lists them."
        );
        return Exit::General.into();
    };
    let layout = settled_layout();
    match resolute::cli::sessions_cmd::verify_chain(&layout, id) {
        Ok(report) => {
            print!("{report}");
            ExitCode::SUCCESS
        }
        Err(unverified) => {
            eprint!("{}", unverified.message);
            unverified.exit.into()
        }
    }
}

fn cmd_sessions_clean(args: &[&str]) -> ExitCode {
    let mut query = resolute::cli::session::CleanQuery::default();
    let mut cascade = None;
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--dry-run" => query.dry_run = true,
            "--older-than" => {
                i += 1;
                match args.get(i).and_then(|v| parse_duration(v)) {
                    Some(secs) => query.older_than_secs = Some(secs),
                    None => {
                        eprintln!(
                            "`--older-than` needs a duration like `7d` or `30d`. Nothing was \
                             deleted."
                        );
                        return Exit::General.into();
                    }
                }
            }
            "--state" => {
                i += 1;
                match args
                    .get(i)
                    .and_then(|v| resolute::session::state::State::parse(v))
                    .filter(|s| s.is_terminal())
                {
                    Some(state) => query.state = Some(state),
                    None => {
                        eprintln!(
                            "`--state` takes one of completed, killed or failed - a session that \
                             is still running cannot be cleaned. Nothing was deleted."
                        );
                        return Exit::General.into();
                    }
                }
            }
            "--cascade" => {
                i += 1;
                match args.get(i) {
                    Some(id) if !id.starts_with('-') => cascade = Some((*id).to_string()),
                    _ => {
                        eprintln!(
                            "`--cascade` needs the session id of the parent. `resolute sessions` \
                             lists them. Nothing was deleted."
                        );
                        return Exit::General.into();
                    }
                }
            }
            other => {
                eprintln!("unexpected argument `{other}`");
                return Exit::General.into();
            }
        }
        i += 1;
    }

    if query.older_than_secs.is_none() && cascade.is_none() {
        let cwd = std::env::current_dir().unwrap_or_default();
        let days = match resolute::config::load_for_cwd(&cwd) {
            Ok(config) => config
                .get("session_retention_days")
                .and_then(|entry| entry.node.as_integer())
                .unwrap_or(7),
            Err(err) => {
                eprintln!(
                    "{}",
                    resolute::cli::Message::error(
                        "resolute sessions clean",
                        &format!("the configuration did not load, so `session_retention_days` is unknown: {err}"),
                        "Fix the configuration, or pass `--older-than` to say how old a session must be. Nothing was deleted.",
                    )
                );
                return Exit::Config.into();
            }
        };
        println!(
            "Finished sessions older than {days} day(s) (`session_retention_days`). \
             Pass `--older-than` to choose another age."
        );
        query.older_than_secs = Some((days.max(1) as u64).saturating_mul(86_400));
    }

    let layout = settled_layout();
    if let Some(named) = cascade.as_deref()
        && !layout.session(named).is_dir()
    {
        eprintln!(
            "No session `{named}` is on this machine, so there is nothing to cascade from. \
             `resolute sessions --all` lists every session. Nothing was deleted."
        );
        return Exit::NotFound.into();
    }
    let dry_run = query.dry_run;
    let cleaning = resolute::cli::sessions_cmd::Cleaning::for_the_clean_command(
        &layout,
        query,
        cascade,
        resolute::storage::perms::Policy::configured_for_operator(),
    );
    if !dry_run {
        for said in cleaning.finish_earlier_removals() {
            println!("{said}");
        }
    }
    let plan = cleaning.plan();
    let not_whole = plan.not_whole();
    let candidates = plan.candidates;
    print!("{}", cleaning.render(&candidates));
    if let Some(held) = resolute::cli::sessions_cmd::Cleaning::held_back(&plan.still_running) {
        println!("\n{held}");
    }
    for said in &not_whole {
        println!("\n{said}");
    }
    if candidates.is_empty() {
        return ExitCode::SUCCESS;
    }
    if dry_run {
        println!(
            "\n{} Nothing was deleted: this was a dry run.",
            cleaning.question(&candidates)
        );
        return ExitCode::SUCCESS;
    }

    use std::io::Write as _;
    print!("\n{} ", cleaning.clean_prompt(&candidates));
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    let read = std::io::stdin().read_line(&mut answer).unwrap_or(0);
    let confirmed = read > 0 && matches!(answer.trim().to_lowercase().as_str(), "y" | "yes");
    if !confirmed {
        if read == 0 {
            eprintln!("Nothing was deleted: there was no answer to read, so nobody confirmed it.");
            return Exit::General.into();
        }
        println!("Nothing was deleted.");
        return ExitCode::SUCCESS;
    }
    let (report, all_went) = cleaning.remove_saying_whether_all_went(&candidates);
    println!("{report}");
    match all_went {
        true => ExitCode::SUCCESS,
        false => Exit::General.into(),
    }
}

fn parse_duration(raw: &str) -> Option<u64> {
    let raw = raw.trim();
    let (digits, unit) = raw.split_at(raw.find(|c: char| !c.is_ascii_digit())?);
    let n: u64 = digits.parse().ok()?;
    Some(match unit {
        "d" => n.saturating_mul(24 * 60 * 60),
        "h" => n.saturating_mul(60 * 60),
        "m" => n.saturating_mul(60),
        "s" => n,
        _ => return None,
    })
}

fn cmd_sessions(args: &[&str]) -> ExitCode {
    if let ["accept", rest @ ..] = args {
        return cmd_sessions_accept(rest);
    }
    if let ["verify", rest @ ..] = args {
        return cmd_sessions_verify(rest);
    }
    if let ["clean", rest @ ..] = args {
        return cmd_sessions_clean(rest);
    }
    let mut query = resolute::cli::session::SessionsQuery::default();
    let mut json = false;
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--all" => query.all = true,
            "--json" => json = true,
            "--agent" => {
                i += 1;
                match args.get(i) {
                    Some(name) if !name.starts_with('-') => query.agent = Some((*name).to_string()),
                    _ => {
                        eprintln!(
                            "`--agent` needs an agent name. `resolute agent list` shows them."
                        );
                        return Exit::General.into();
                    }
                }
            }
            "--limit" => {
                i += 1;
                match args.get(i).and_then(|v| v.parse::<usize>().ok()) {
                    Some(n) => query.limit = n,
                    None => {
                        eprintln!("--limit needs a number");
                        return Exit::General.into();
                    }
                }
            }
            other => {
                eprintln!(
                    "unexpected argument `{other}`\n\
                     usage: resolute sessions [--all] [--agent <name>] [--limit <n>]\n\
                     \x20      resolute sessions clean [--older-than <duration>] \
                     [--state <state>] [--dry-run] [--cascade <id>]\n\
                     \x20      resolute sessions verify <session-id>\n       resolute sessions accept <session-id>"
                );
                return Exit::General.into();
            }
        }
        i += 1;
    }
    let layout = settled_layout();
    if let Ok(client) = resolute::cli::client::Client::connect(&layout.socket())
        && let Some(data) = match client.request(
            &resolute::daemon::protocol::ClientMessage::List { all: query.all },
            |frame| match frame {
                resolute::daemon::protocol::ServerMessage::Reply { data } => Some(Ok(data.clone())),
                _ => None,
            },
        ) {
            Ok(data) => Some(data),
            Err(why) if client.the_daemon_refused_this_connection() => {
                eprintln!("{why}");
                return Exit::General.into();
            }
            Err(_) => None,
        }
        && let Some(rows) = data["sessions"].as_array()
        && !rows.is_empty()
    {
        let (held, mut unread, matching) = resolute::cli::sessions_cmd::and_the_sessions_off_the_daemon(
            &layout,
            resolute::cli::sessions_cmd::rows_the_daemon_holds(&layout, rows, &query),
            &query,
        );
        unread.extend(
            data["unreadable"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|entry| entry.as_str().map(str::to_string)),
        );
        if !held.is_empty() {
            let notes = resolute::cli::sessions_cmd::daemon_listing_notes(&held, &unread);
            let table = match resolute::cli::sessions_cmd::showing_some(held.len(), matching, &query) {
                Some(showing) => format!("{}\n{showing}", resolute::cli::sessions_cmd::sessions_table(&held)),
                None => resolute::cli::sessions_cmd::sessions_table(&held),
            };
            println!(
                "{}",
                match json {
                    true => resolute::cli::sessions_cmd::sessions_document(&held, &query, matching, &unread),
                    false => match &notes {
                        Some(said) => format!("{table}\n{said}"),
                        None => table,
                    },
                }
            );
            return match unread.is_empty() {
                true => ExitCode::SUCCESS,
                false => Exit::General.into(),
            };
        }
    }
    let (said, whole) = match json {
        true => resolute::cli::sessions_cmd::json_listing_and_whether_it_is_whole(&layout, &query),
        false => resolute::cli::sessions_cmd::listing_and_whether_it_is_whole(&layout, &query),
    };
    println!("{said}");
    match whole {
        true => ExitCode::SUCCESS,
        false => Exit::General.into(),
    }
}

fn numeric_flag<T: std::str::FromStr>(flag: &str, value: Option<&&str>) -> Result<T, String> {
    match value {
        Some(raw) if !raw.starts_with('-') => raw
            .parse::<T>()
            .map_err(|_| format!("`{flag}` needs a number, and `{raw}` is not one.")),
        _ => Err(format!("`{flag}` needs a number.")),
    }
}

fn cmd_log(id: &str, args: &[&str]) -> ExitCode {
    let mut query = resolute::cli::session::LogQuery::default();
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--raw" => query.raw = true,
            "--verbose" => query.verbose = true,
            "--relay" => query.relay = true,
            "--context" => query.context = true,
            "--tail" => {
                i += 1;
                match numeric_flag::<usize>("--tail", args.get(i)) {
                    Ok(n) => query.tail = Some(n),
                    Err(why) => {
                        eprintln!("{why}");
                        return Exit::General.into();
                    }
                }
            }
            "--from" => {
                i += 1;
                match numeric_flag::<u64>("--from", args.get(i)) {
                    Ok(n) => query.from = Some(n),
                    Err(why) => {
                        eprintln!("{why}");
                        return Exit::General.into();
                    }
                }
            }
            "--to" => {
                i += 1;
                match numeric_flag::<u64>("--to", args.get(i)) {
                    Ok(n) => query.to = Some(n),
                    Err(why) => {
                        eprintln!("{why}");
                        return Exit::General.into();
                    }
                }
            }
            other => {
                eprintln!("unexpected argument `{other}`");
                return Exit::General.into();
            }
        }
        i += 1;
    }
    if query.context && (query.raw || query.relay || query.tail.is_some() || query.from.is_some() || query.to.is_some()) {
        eprintln!("`--context` reports the whole session; it does not take `--raw`, `--relay`, `--tail`, `--from` or `--to`. Remove those flags to read the receipt, or remove `--context` to read filtered log lines.");
        return Exit::General.into();
    }
    let layout = settled_layout();
    if query.context {
        return match resolute::cli::sessions_cmd::context_receipt(&layout, id, query.verbose) {
            Ok(out) => {
                println!("{out}");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("{err}");
                err.exit.into()
            }
        };
    }
    match resolute::cli::sessions_cmd::log(&layout, id, &query) {
        Ok(out) => {
            println!("{out}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("{err}");
            err.exit.into()
        }
    }
}

fn cmd_models(args: &[&str]) -> ExitCode {
    let layout = settled_layout();
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let cfg = config::load_for_cwd(&cwd).ok();
    match resolute::cli::models::run(&layout, cfg.as_ref(), args) {
        Ok(out) => {
            println!("{out}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("{err}");
            err.exit.into()
        }
    }
}

fn cmd_config_secrets() -> ExitCode {
    let cwd = std::env::current_dir().unwrap_or_default();
    let cfg = match config::load_for_cwd(&cwd) {
        Ok(cfg) => cfg,
        Err(_) => {
            return Exit::Config.into();
        }
    };
    for warning in cfg.warnings() {
        eprintln!("{warning}");
    }
    let keys = config::configured_secret_keys(&cfg);
    if keys.is_empty() {
        let secrets = config::secrets_file_for(&home_root());
        println!(
            "No secret values configured. Credentials go in {} (mode 0600), not config.toml. Set: dashboard Settings, an environment variable, or edit that file.",
            secrets.display()
        );
        return ExitCode::SUCCESS;
    }
    for secret in resolute::security::secrets::configured_secrets(&keys) {
        println!("{} = {}", secret.name, secret.value);
    }
    ExitCode::SUCCESS
}

fn cmd_config_show(json: bool) -> ExitCode {
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(err) => {
            eprintln!("error: cannot determine the current directory: {err}");
            return ExitCode::FAILURE;
        }
    };

    match config::load_for_cwd(&cwd) {
        Ok(cfg) => {
            for warning in cfg.warnings() {
                eprintln!("{warning}");
            }
            match json {
                true => println!("{}", config::settings_document(&cfg)),
                false => print!("{}", config::render_show(&cfg)),
            }
            ExitCode::SUCCESS
        }
        Err(_) => Exit::Config.into(),
    }
}

fn cmd_daemon_start() -> ExitCode {
    match std::env::current_exe().map_err(|why| why.to_string()).and_then(|exe| resolute::update::apply::recover_unconfirmed(&exe)) {
        Ok(resolute::update::apply::Recovery::Restored(said)) | Err(said) => { eprintln!("{said}"); return Exit::General.into(); }
        Ok(resolute::update::apply::Recovery::Notice(said)) => eprintln!("{said}"),
        Ok(_) => {}
    }
    let (cfg, home) = match load_daemon_context() {
        Ok(pair) => pair,
        Err(code) => return code,
    };

    let layout = resolute::storage::Layout::at(&home).as_configured(Some(&cfg));
    let silent_setup =
        match resolute::setup::silent::run(&layout, resolute::storage::perms::Policy::configured_in(&cfg)) {
            Ok(outcome) => outcome,
            Err(err) => {
                eprintln!("error: {err}");
                return ExitCode::FAILURE;
            }
        };

    let settings = resolute::daemon::DaemonSettings::from_config(&cfg, &home);
    let started_by_its_unit = resolute::setup::systemd::started_by_its_unit(&settings.layout);
    if let Some(unit) = resolute::setup::systemd::a_start_systemd_should_make(
        started_by_its_unit,
        resolute::setup::systemd::waiting_unit(&settings.layout),
        resolute::daemon::pidfile::read_live_pid(&settings.layout.pid()).is_some(),
    ) {
        return start_through_systemd(&settings.layout, &unit);
    }
    let _one_start = match resolute::daemon::pidfile::StartLock::claim_the_start(&settings.layout.pid()) {
        Ok(lock) => lock,
        Err(why) => {
            if let Some(said) = resolute::setup::systemd::a_unit_start_beside_a_live_daemon(
                started_by_its_unit,
                std::env::var("RESOLUTE_UNIT").ok().as_deref(),
                &settings.layout,
            ) {
                eprintln!("{said}");
                return ExitCode::SUCCESS;
            }
            eprintln!("{why}");
            return Exit::General.into();
        }
    };

    match resolute::setup::systemd::refresh_on_daemon_start(&settings.layout, started_by_its_unit) {
        Ok(true) => return ExitCode::SUCCESS,
        Ok(false) => {},
        Err(why) => eprintln!("{why}"),
    }

    let log = match resolute::daemon::log::DaemonLog::open_at_level(
        &settings.layout.daemon_log(),
        settings.foreground,
        settings.log_level,
    ) {
        Ok(log) => std::sync::Arc::new(log),
        Err(err) => {
            eprintln!(
                "error: cannot open the daemon log at {}: {err}",
                settings.layout.daemon_log().display()
            );
            return ExitCode::FAILURE;
        }
    };

    if let Some(said) = resolute::daemon::space::carry_unwritten_lines_from_before(log.path()) {
        log.warn(&said);
    }

    if silent_setup.is_first_run() {
        let mut what = Vec::new();
        if !silent_setup.created_dirs.is_empty() {
            what.push(format!("{} directories", silent_setup.created_dirs.len()));
        }
        if silent_setup.wrote_config {
            what.push("config.toml".to_string());
        }
        log.log(
            resolute::daemon::log::Level::Info,
            &format!(
                "first start: created {} under {}",
                what.join(" and "),
                layout.root().display()
            ),
        );
    }

    for (name, why) in resolute::mcp::stdio::connect_global(&cfg) {
        log.log(
            resolute::daemon::log::Level::Warn,
            &format!(
                "the global MCP server `{name}` did not connect at daemon start: {why}. \
                 Sessions will connect it themselves; `resolute mcp list` reports it."
            ),
        );
    }

    resolute::tools::exec::limit_concurrent_tool_executions(
        settings.max_concurrent_tool_executions.max(1) as usize,
    );
    let registry = resolute::daemon::registry::Registry::with_limit(
        home_root(),
        resolute::daemon::perm::Broker::new(),
        settings.sessions_that_fit(),
    )
    .slots_held_down_by_memory((settings.sessions_that_fit() as i64) < settings.max_concurrent_sessions);
    let daemon = resolute::daemon::Daemon::with_registry(settings, log, registry);

    let runtime = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("error: cannot start the async runtime: {err}");
            return ExitCode::FAILURE;
        }
    };

    match runtime.block_on(daemon.run()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn start_through_systemd(layout: &resolute::storage::Layout, unit: &str) -> ExitCode {
    let service = format!("{unit}.service");
    if let Err(why) = resolute::setup::systemd::systemctl_user(&["start", &service]) {
        eprintln!("systemd is listening on {unit}.socket for this home and did not start {service}: {why}. Nothing else was started. `systemctl --user status {service}` says why.");
        return Exit::General.into();
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        if let resolute::daemon::pidfile::Daemon::Live(pid) = resolute::daemon::pidfile::daemon_at(&layout.pid()) {
            println!("Daemon started through systemd ({service}), pid {pid}.");
            return ExitCode::SUCCESS;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    eprintln!("systemd was asked to start {service}, and no daemon was running 30s later. `systemctl --user status {service}` and the daemon log say why.");
    Exit::General.into()
}

fn cmd_daemon_stop() -> ExitCode {
    match stop_the_daemon() {
        Ok(()) => ExitCode::SUCCESS,
        Err(code) => code,
    }
}

fn cmd_daemon_restart() -> ExitCode {
    let (cfg, home) = match load_daemon_context() {
        Ok(pair) => pair,
        Err(code) => return code,
    };
    let settings = resolute::daemon::DaemonSettings::from_config(&cfg, &home);
    let running = resolute::daemon::pidfile::read_live_pid(&settings.layout.pid());
    resolute::daemon::carried::keep_what_the_daemon_handed(running);
    if let Err(why) = resolute::daemon::carried::a_restart_of(running, settings.layout.root()) {
        eprintln!(
            "The restart could not record where the dashboard listens ({why}), so the restarted dashboard could \
             come back on another port, where a page left open would ask whatever took this one. Nothing was \
             restarted. The operator repairs permissions in {} and retries.",
            settings.layout.root().display()
        );
        return Exit::General.into();
    }
    if let Some(unit) = resolute::setup::systemd::runs_the_daemon(&settings.layout, resolute::daemon::pidfile::read_live_pid(&settings.layout.pid())) {
        resolute::daemon::carried::let_the_handed_go();
        let socket = format!("{unit}.socket");
        let service = format!("{unit}.service");
        if let Err(why) = resolute::setup::systemd::systemctl_user(&["start", &socket])
            .and_then(|()| resolute::setup::systemd::systemctl_user(&["restart", &service]))
        {
            resolute::daemon::carried::a_restart_did_not_happen(settings.layout.root());
            eprintln!(
                "systemd did not restart {service}: {why}. Nothing else was tried. \
                 `systemctl --user status {service}` says why."
            );
            return Exit::General.into();
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline {
            if let resolute::daemon::pidfile::Daemon::Live(pid) = resolute::daemon::pidfile::daemon_at(&settings.layout.pid()) {
                println!("Daemon restarted through systemd ({service}), pid {pid}.");
                return ExitCode::SUCCESS;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        eprintln!(
            "systemd was asked to restart {service}, and no daemon was running 30s later. \
             `systemctl --user status {service}` and the daemon log say why."
        );
        return Exit::General.into();
    }
    match stop_the_daemon() {
        Ok(()) => {
            println!("Starting the daemon in this terminal, as `resolute daemon start` does.");
            cmd_daemon_start()
        }
        Err(code) => {
            resolute::daemon::carried::a_restart_did_not_happen(settings.layout.root());
            code
        }
    }
}

fn stop_the_daemon() -> Result<(), ExitCode> {
    let (cfg, home) = load_daemon_context()?;
    let settings = resolute::daemon::DaemonSettings::from_config(&cfg, &home);

    if let Some(unit) = resolute::setup::systemd::runs_the_daemon(&settings.layout, resolute::daemon::pidfile::read_live_pid(&settings.layout.pid())) {
        let socket = format!("{unit}.socket");
        let service = format!("{unit}.service");
        if let Err(why) = resolute::setup::systemd::systemctl_user(&["stop", &socket, &service]) {
            eprintln!(
                "systemd did not stop {service} and {socket}: {why}. Nothing else was tried. \
                 `systemctl --user status {service}` says why."
            );
            return Err(Exit::General.into());
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(settings.shutdown_grace_secs + 15);
        while std::time::Instant::now() < deadline {
            match resolute::daemon::pidfile::daemon_at(&settings.layout.pid()) {
                resolute::daemon::pidfile::Daemon::NotRunning => {
                    println!("{}", resolute::setup::systemd::stopped_until(&unit, resolute::setup::systemd::SystemdHost::enabled_for_login(&resolute::setup::systemd::RealHost, &unit).as_deref()));
                    return Ok(());
                }
                resolute::daemon::pidfile::Daemon::CannotTell(why) => {
                    eprintln!(
                        "systemd was asked to stop {service} and {socket}, and whether a daemon is still running cannot be told: {why}. \
                         Nothing else was tried. Run this as the account that started the daemon, or check that process yourself."
                    );
                    return Err(Exit::General.into());
                }
                resolute::daemon::pidfile::Daemon::Live(_) => {}
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let still = match resolute::daemon::pidfile::daemon_at(&settings.layout.pid()) {
            resolute::daemon::pidfile::Daemon::Live(pid) => format!("the daemon (pid {pid}) was still running afterwards"),
            resolute::daemon::pidfile::Daemon::NotRunning => {
                println!(
                    "systemd was asked to stop {service} and {socket}, and no daemon is running now. \
                     `resolute run` starts one directly when it needs one; `systemctl --user start \
                     {socket}` puts systemd back in charge."
                );
                return Ok(());
            }
            resolute::daemon::pidfile::Daemon::CannotTell(why) => {
                eprintln!(
                    "systemd was asked to stop {service} and {socket}, and whether a daemon is still running cannot be told: {why}. \
                     Nothing else was tried. Run this as the account that started the daemon, or check that process yourself."
                );
                return Err(Exit::General.into());
            }
        };
        println!("systemd was asked to stop {service} and {socket}, and {still}. Stopping it directly.");
    }

    let pid = match resolute::daemon::pidfile::daemon_at(&settings.layout.pid()) {
        resolute::daemon::pidfile::Daemon::Live(pid) => pid,
        resolute::daemon::pidfile::Daemon::NotRunning => {
            println!("Daemon not running.");
            return Ok(());
        }
        resolute::daemon::pidfile::Daemon::CannotTell(why) => {
            eprintln!(
                "Whether the daemon is running cannot be told: {why}. Nothing was stopped. \
                 Run this as the account that started the daemon, or check that process yourself."
            );
            return Err(Exit::General.into());
        }
    };

    match resolute::daemon::pidfile::signal_the_daemon(&settings.layout.pid(), pid, libc::SIGTERM) {
        Ok(resolute::daemon::pidfile::Signaled::Sent) => {}
        Ok(resolute::daemon::pidfile::Signaled::Gone) => {
            println!("Daemon not running: the process at pid {pid} exited before it was signaled.");
            return Ok(());
        }
        Ok(resolute::daemon::pidfile::Signaled::NotThisHomesDaemon) => {
            eprintln!("{} Nothing was stopped.", resolute::daemon::pidfile::not_this_homes_daemon(pid, &settings.layout.pid()));
            return Err(Exit::General.into());
        }
        Err(_) => {
            eprintln!("Cannot signal the daemon at pid {pid}: this account may not signal it. A daemon another account started is stopped by that account. Nothing was stopped.");
            return Err(Exit::General.into());
        }
    }

    let limit = std::time::Duration::from_secs(settings.shutdown_grace_secs + 15);
    let deadline = std::time::Instant::now() + limit;
    while std::time::Instant::now() < deadline {
        if !resolute::daemon::pidfile::process_is_running(pid) {
            println!("Daemon stopped.");
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    eprintln!(
        "The daemon (pid {pid}) was asked to stop and was still running after {}s. \
         `resolute daemon stop` sends the same request again. `kill -KILL {pid}` ends it: \
         the sessions it held are recorded as in flight, and `resolute resume <id>` \
         picks each up. Then `resolute daemon start`.",
        limit.as_secs()
    );
    Err(Exit::General.into())
}

fn cmd_daemon_status(json: bool) -> ExitCode {
    let (cfg, home) = match load_daemon_context() {
        Ok(pair) => pair,
        Err(code) => return code,
    };
    let settings = resolute::daemon::DaemonSettings::from_config(&cfg, &home);

    let held = resolute::daemon::pidfile::daemon_at(&settings.layout.pid());
    let live = match &held {
        resolute::daemon::pidfile::Daemon::Live(pid) => Some(*pid),
        _ => None,
    };
    let armed = match (&held, live) {
        (resolute::daemon::pidfile::Daemon::NotRunning, None) => resolute::setup::systemd::managing_unit(&settings.layout)
            .filter(|unit| resolute::setup::systemd::socket_is_listening(unit)),
        _ => None,
    };
    let cannot_tell = match &held {
        resolute::daemon::pidfile::Daemon::CannotTell(why) => Some(why.clone()),
        _ => None,
    };
    let asked = live.and_then(|_| {
        resolute::cli::client::Client::connect(&settings.layout.socket())
            .and_then(|client| client.ask_what_the_daemon_is_doing())
            .map_err(|why| eprintln!("The daemon's process is alive and it did not say how it is: {why}"))
            .ok()
    });
    if json {
        let mut out = asked.clone().unwrap_or_else(|| {
            let state = match (live, &cannot_tell, &armed) {
                (Some(_), _, _) => "unanswered",
                (None, Some(_), _) => "cannot_tell",
                (None, None, Some(_)) => "waiting",
                (None, None, None) => "stopped",
            };
            serde_json::json!({ "state": state, "pid": live })
        });
        if let Some(why) = &cannot_tell {
            out["why"] = serde_json::json!(why);
        }
        if let Some(unit) = &armed {
            out["socket_unit"] = serde_json::json!(format!("{unit}.socket"));
        }
        out["socket"] = serde_json::json!(settings.layout.socket().display().to_string());
        println!("{out}");
        return match (&asked, live, &cannot_tell) {
            (None, Some(_), _) | (None, None, Some(_)) => Exit::General.into(),
            _ => ExitCode::SUCCESS,
        };
    }
    match live {
        Some(pid) => {
            let Some(status) = asked else {
                println!("state: unanswered");
                println!("pid: {pid}");
                println!("socket: {}", settings.layout.socket().display());
                return Exit::General.into();
            };
            let number = |key: &str| status.get(key).and_then(serde_json::Value::as_u64).unwrap_or(0);
            println!("state: {}", status.get("state").and_then(serde_json::Value::as_str).unwrap_or("unknown"));
            println!("pid: {pid}");
            println!("uptime: {}", resolute::daemon::uptime_words(number("uptime_secs")));
            println!("active sessions: {}", number("active_sessions"));
            println!("detached sessions: {}", number("detached_sessions"));
            if let Some(states) = status.get("sessions_by_state").and_then(serde_json::Value::as_object)
                && !states.is_empty()
            {
                let listed: Vec<String> = states.iter().map(|(state, count)| format!("{state} {count}")).collect();
                println!("sessions by state: {}", listed.join(", "));
            }
            for held_out in status.get("held_out").and_then(serde_json::Value::as_array).into_iter().flatten().filter_map(serde_json::Value::as_str) {
                println!("held out: {held_out}");
            }
            for warning in status.get("warnings").and_then(serde_json::Value::as_array).into_iter().flatten().filter_map(serde_json::Value::as_str) {
                println!("warning: {warning}");
            }
            if let Some(kb) = status.get("memory_rss_kb").and_then(serde_json::Value::as_u64) {
                println!("memory: {} MiB", kb / 1024);
            }
            println!("socket: {}", settings.layout.socket().display());
            ExitCode::SUCCESS
        }
        None if cannot_tell.is_some() => {
            println!("state: cannot tell");
            println!("why: {}", cannot_tell.unwrap_or_default());
            println!("Run this as the account that started the daemon, or check that process yourself.");
            Exit::General.into()
        }
        None if armed.is_some() => {
            let unit = armed.unwrap_or_default();
            println!("state: waiting");
            println!("socket: {}", settings.layout.socket().display());
            println!("{unit}.socket is listening, and systemd starts the daemon on the first command that connects.");
            ExitCode::SUCCESS
        }
        None => {
            println!("state: stopped");
            println!("{}", resolute::cli::client::how_to_start_the_daemon());
            ExitCode::SUCCESS
        }
    }
}

fn load_daemon_context() -> Result<(resolute::config::Config, std::path::PathBuf), ExitCode> {
    let cfg = config::load_for_the_daemon(&home_root()).map_err(|err| {
        eprint!("{err}");
        ExitCode::from(Exit::Config)
    })?;
    for warning in cfg.warnings() {
        eprintln!("{warning}");
    }

    Ok((cfg, home_root()))
}

fn cmd_setup(step: Option<&str>, answers_on_stdin: bool) -> ExitCode {
    if step == Some("systemd-refresh") {
        return match std::env::current_exe().map_err(|why| why.to_string())
            .and_then(|binary| resolute::setup::systemd::refresh_after_upgrade(&binary, None)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(why) => { eprintln!("{why}"); Exit::General.into() }
        };
    }
    let Some(which) = resolute::setup::Which::parse(step) else {
        eprintln!(
            "error: '{}' is not a setup step: model, systemd, credentials, updates, dashboard, programs, platforms, doctor (none: all), or systemd-refresh on its own.",
            step.unwrap_or("")
        );
        return Exit::General.into();
    };

    if which == resolute::setup::Which::Credentials
        && let Err(why) = resolute::setup::an_operator_is_at_the_terminal(false) {
            eprintln!("The operator must change the user password in their own terminal with a TTY on stdin. {why} A forgotten password requires `{}`.", resolute::daemon::credentials::reset_command());
            return Exit::General.into();
        }
    let reset_for_the_sudo_user = match which {
        resolute::setup::Which::Credentials => match resolute::setup::credentials::the_installation_root_resets() {
            Ok(found) => found,
            Err(why) => {
                eprintln!("{why}");
                return Exit::General.into();
            }
        },
        _ => None,
    };
    let layout = match &reset_for_the_sudo_user {
        Some(root) => {
            println!("Resetting the installation at {} (the account that ran sudo).", root.display());
            resolute::storage::Layout::this_process_runs_on(root);
            resolute::storage::Layout::at(root)
        }
        None => {
            if let Err(why) = resolute::storage::Layout::try_of_this_operator() {
                eprintln!("{}", resolute::cli::Message::error("resolute setup", &why, ""));
                return Exit::Config.into();
            }
            settled_layout()
        },
    };

    if let Some(named) = resolute::config::load::config_named_elsewhere_than(&layout.config()) {
        eprintln!(
            "{}",
            resolute::cli::Message::error(
                "resolute setup",
                &resolute::config::load::setup_refused_under_another_config(&layout.config(), &named),
                "Run `resolute setup` without `--config` and with RESOLUTE_CONFIG unset (`env -u RESOLUTE_CONFIG resolute setup`), or change the named file with `resolute --config <file> config set`.",
            )
        );
        return Exit::General.into();
    }

    if reset_for_the_sudo_user.is_none() && let Err(err) = resolute::setup::silent::run(&layout, resolute::storage::perms::Policy::configured_for_operator()) {
        eprintln!("error: {err}");
        return ExitCode::FAILURE;
    }

    if which != resolute::setup::Which::Doctor && let Err(why) = resolute::setup::an_operator_is_at_the_terminal(answers_on_stdin && which != resolute::setup::Which::Credentials) {
        println!("{why}");
        if which != resolute::setup::Which::All && which != resolute::setup::Which::Programs {
            eprintln!(
                "No terminal to answer from: `resolute setup {}` stopped. Run it from a terminal.",
                step.unwrap_or_default()
            );
            return Exit::General.into();
        }
        println!("{}", unattended_setup_sentence(
            std::env::var_os("PATH").as_deref(),
            std::env::current_exe().ok().as_deref(),
            std::env::var_os("HOME").as_deref().map(std::path::Path::new),
        ));
        for line in resolute::setup::programs::for_the_unattended(&resolute::install::optional::what_this_machine_lacks()) {
            println!("{line}");
        }
        return ExitCode::SUCCESS;
    }

    let mut prompt = resolute::setup::prompt::Terminal::stdio();
    let outcome = if which == resolute::setup::Which::Credentials {
        resolute::setup::credentials::run(&mut prompt, &layout, false).map(|_| ())
    } else {
        let unit_dir = match resolute::setup::systemd::user_unit_dir() {
            Ok(dir) => dir,
            Err(why) => {
                eprintln!("{}", resolute::cli::Message::error("resolute setup", &why, ""));
                return Exit::Config.into();
            }
        };
        let pid_path = layout.pid();
        let mut probe = resolute::setup::model::LiveProbe;
        let ollama = resolute::setup::model::OllamaCommand;
        let host = resolute::setup::systemd::RealHost;
        let daemon = resolute::setup::doctor::PidFileStatus(&pid_path);
        let mut installer = resolute::setup::programs::Shell;

        let mut env = resolute::setup::Env {
            layout: &layout,
            policy: resolute::storage::perms::Policy::configured_for_operator(),
            probe: &mut probe,
            ollama: &ollama,
            host: &host,
            daemon: &daemon,
            unit_dir,
            lacking: resolute::install::optional::what_this_machine_lacks(),
            installer: &mut installer,
        };

        if which == resolute::setup::Which::All {
            resolute::setup::cadence::run(&mut prompt, &mut env, env!("CARGO_PKG_VERSION"), true)
                .map(|_| ())
        } else {
            resolute::setup::run(&mut prompt, &mut env, which).map(|_| ())
        }
    };
    if let Err(err) = &outcome
        && err.kind() == std::io::ErrorKind::UnexpectedEof
        && let Some(said) = prompt.ended_part_way(&resolute::setup::cadence::command_line(
            &step.map_or_else(|| "setup".to_string(), |named| format!("setup {named}")),
            std::env::var_os("PATH").as_deref(),
            std::env::current_exe().ok().as_deref(),
            std::env::var_os("HOME").as_deref().map(std::path::Path::new),
        ))
    {
        println!();
        eprintln!("{said}");
        return Exit::General.into();
    }
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof && which == resolute::setup::Which::All => {
            println!();
            println!("{}", unattended_setup_sentence(
                std::env::var_os("PATH").as_deref(),
                std::env::current_exe().ok().as_deref(),
                std::env::var_os("HOME").as_deref().map(std::path::Path::new),
            ));
            for line in resolute::setup::programs::for_the_unattended(&resolute::install::optional::what_this_machine_lacks()) {
                println!("{line}");
            }
            ExitCode::SUCCESS
        }
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
            eprintln!(
                "No terminal to answer from: `resolute setup {}` stopped. Run it from a terminal.",
                step.unwrap_or_default()
            );
            Exit::General.into()
        }
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn unattended_setup_sentence(
    path: Option<&std::ffi::OsStr>,
    exe: Option<&std::path::Path>,
    home: Option<&std::path::Path>,
) -> String {
    let (program, repair) = match resolute::setup::cadence::placement(path, exe, home) {
        resolute::setup::cadence::Placement::OnPath => ("resolute".to_string(), String::new()),
        resolute::setup::cadence::Placement::OffPath { program, repair } => {
            (program, format!("\n`resolute` alone is not on this shell's PATH{repair}."))
        }
    };
    format!(
        "No terminal: setup stopped. Resolute is installed.\n\
         From a terminal, run `{program} setup`, or `{program} run` (offers the same walkthrough).{repair}"
    )
}

fn cmd_undo(seq: &str, args: &[&str]) -> ExitCode {
    let Ok(seq) = seq.parse::<u64>() else {
        eprintln!("usage: resolute undo <seq> [--cascade] [--force] [--session <id>]\n`{seq}` is not a seq.");
        return Exit::General.into();
    };

    let mut cascade = false;
    let mut force = false;
    let mut session: Option<String> = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match *arg {
            "--cascade" => cascade = true,
            "--force" => force = true,
            "--session" => match rest.next() {
                Some(id) => session = Some((*id).to_string()),
                None => {
                    eprintln!("--session needs a session id");
                    return Exit::General.into();
                }
            },
            other => {
                eprintln!("unexpected argument `{other}`");
                return Exit::General.into();
            }
        }
    }

    let layout = settled_layout();
    let cwd = std::env::current_dir().unwrap_or_default();
    let cfg = config::load_for_cwd(&cwd).ok();
    let policy = resolute::storage::perms::Policy::from_config(
        cfg.as_ref()
            .and_then(|c| c.get("file_permissions"))
            .and_then(|e| e.node.as_str()),
    )
    .unwrap_or_default();
    let threshold = cfg
        .as_ref()
        .map(resolute::events::log::threshold_from_config)
        .unwrap_or(resolute::events::log::DEFAULT_INLINE_THRESHOLD_BYTES);

    let session = match session {
        Some(id) => id,
        None => {
            let here = resolute::config::load::nearest_project(&cwd, layout.root());
            let in_this_project: Vec<_> = resolute::cli::sessions_cmd::scan(&layout)
                .into_iter()
                .filter(|row| std::path::Path::new(&row.project) == here || std::path::Path::new(&row.project) == cwd)
                .collect();
            let writing = resolute::cli::sessions_cmd::with_a_write_at(&layout, &in_this_project, seq, cascade);
            if writing.len() > 1 {
                eprintln!(
                    "Seq {seq} is a write in {} sessions of this project, so none was undone. `--session <id>` chooses:",
                    writing.len()
                );
                for row in &writing {
                    eprintln!(
                        "  {}  started {}{}",
                        row.id,
                        row.started,
                        row.agent.as_deref().map(|agent| format!("  agent `{agent}`")).unwrap_or_default()
                    );
                }
                return Exit::General.into();
            }
            match writing.into_iter().next().or_else(|| in_this_project.into_iter().next()) {
                Some(row) => row.id,
                None => {
                    eprintln!(
                        "No session of this project ({}) is on disk to undo anything in. \
                         `--session <id>` names one; `resolute sessions --all` lists them.",
                        here.display()
                    );
                    return Exit::NotFound.into();
                }
            }
        }
    };

    if resolute::session::live::is_id(&session) {
        match resolute::storage::presence::at(&layout.session(&session)) {
            resolute::storage::presence::Presence::Absent => {
                eprintln!("There is no session {session} on this machine, so nothing was undone. `resolute sessions --all` lists the sessions it holds.");
                return Exit::NotFound.into();
            }
            resolute::storage::presence::Presence::Unexaminable(err) => {
                eprintln!("{} could not be examined: {err}. Nothing was undone; whether the session exists cannot be answered until it can be read.", layout.session(&session).display());
                return Exit::PermissionDenied.into();
            }
            _ => {}
        }
    }
    match resolute::cli::sessions_cmd::undo(&layout, &session, seq, cascade, force, policy, threshold) {
        Ok(undone) => {
            println!("{} (session {session})", undone.notice());
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{message}");
            Exit::General.into()
        }
    }
}

fn cmd_mcp_reconnect(args: &[&str]) -> ExitCode {
    let mut server: Option<&str> = None;
    let mut session: Option<String> = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match *arg {
            "--session" => match rest.next() {
                Some(id) => session = Some((*id).to_string()),
                None => {
                    eprintln!("--session needs a session id");
                    return Exit::General.into();
                }
            },
            other if server.is_none() => server = Some(other),
            other => {
                eprintln!("unexpected argument `{other}`");
                return Exit::General.into();
            }
        }
    }
    let Some(server) = server else {
        eprintln!("usage: resolute mcp reconnect <name> [--session <id>]");
        return Exit::General.into();
    };

    let client = match daemon_client() {
        Ok(client) => client,
        Err(code) => return code,
    };
    let session = match session {
        Some(id) => id,
        None => {
            let cwd = std::env::current_dir().unwrap_or_default();
            match latest_session(&client, &cwd) {
                Ok(Some(id)) => id,
                Ok(None) => {
                    eprintln!(
                        "No live session to reconnect an MCP server in. \
                         Name one with --session <id>."
                    );
                    return Exit::General.into();
                }
                Err(why) => {
                    eprintln!("The daemon did not say which session is the latest here, so no MCP server was reconnected: {why}");
                    return Exit::General.into();
                }
            }
        }
    };

    match client.request(
        &resolute::daemon::protocol::ClientMessage::McpReconnect {
            session_id: session.clone(),
            server: server.to_string(),
        },
        |frame| match frame {
            resolute::daemon::protocol::ServerMessage::Reply { data } => Some(Ok(data.clone())),
            resolute::daemon::protocol::ServerMessage::Error { message } => {
                Some(Err(message.clone()))
            }
            _ => None,
        },
    ) {
        Ok(data) if data["success"] == serde_json::Value::Bool(true) => {
            println!("MCP server `{server}` reconnected in session {session}.");
            ExitCode::SUCCESS
        }
        Ok(data) => {
            eprintln!(
                "Could not reconnect `{server}`: {}",
                data["error"]
                    .as_str()
                    .unwrap_or("the session did not say why")
            );
            Exit::General.into()
        }
        Err(message) => {
            eprintln!("{message}");
            Exit::General.into()
        }
    }
}

fn mcp_config() -> Result<resolute::config::Config, ExitCode> {
    let cwd = std::env::current_dir().unwrap_or_default();
    config::load_for_cwd(&cwd).map_err(|_| Exit::Config.into())
}

fn mcp_outcome(outcome: resolute::cli::mcp_cmd::Outcome) -> ExitCode {
    if outcome.ok {
        print!("{}", outcome.text);
        ExitCode::SUCCESS
    } else {
        eprint!("{}", outcome.text);
        Exit::General.into()
    }
}

fn cmd_mcp_add(args: &[&str]) -> ExitCode {
    use resolute::cli::mcp_cmd::NewServer;

    const USAGE: &str = "usage: resolute mcp add <name> [--transport stdio|unix|sse|http|websocket|ws] \
                         [--command <program>] [--args A,B] [--url <url>] \
                         [--socket-path <path>] [--trust full|trusted|read-only|ask-each]";

    let mut name: Option<&str> = None;
    let mut spec = NewServer::default();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let value = |flag: &str,
                     rest: &mut std::slice::Iter<&str>,
                     flags_allowed: bool|
         -> Option<String> {
            match rest.next() {
                Some(v) if flags_allowed || !v.starts_with("--") => Some((*v).to_string()),
                _ => {
                    eprintln!("{flag} needs a value.\n{USAGE}");
                    None
                }
            }
        };
        match *arg {
            "--transport" => match value("--transport", &mut rest, false) {
                Some(v) => spec.transport = Some(v),
                None => return Exit::General.into(),
            },
            "--command" => match value("--command", &mut rest, false) {
                Some(v) => spec.command = Some(v),
                None => return Exit::General.into(),
            },
            "--url" => match value("--url", &mut rest, false) {
                Some(v) => spec.url = Some(v),
                None => return Exit::General.into(),
            },
            "--socket-path" => match value("--socket-path", &mut rest, false) {
                Some(v) => spec.socket_path = Some(v),
                None => return Exit::General.into(),
            },
            "--trust" => match value("--trust", &mut rest, false) {
                Some(v) => spec.trust = Some(v),
                None => return Exit::General.into(),
            },
            "--args" => match value("--args", &mut rest, true) {
                Some(v) => {
                    spec.args = v
                        .split(',')
                        .map(str::trim)
                        .filter(|a| !a.is_empty())
                        .map(str::to_string)
                        .collect();
                }
                None => return Exit::General.into(),
            },
            other if name.is_none() && !other.starts_with("--") => name = Some(other),
            other => {
                eprintln!("unexpected argument `{other}`.\n{USAGE}");
                return Exit::General.into();
            }
        }
    }
    let Some(name) = name else {
        eprintln!("{USAGE}");
        return Exit::General.into();
    };
    let cfg = match mcp_config() {
        Ok(cfg) => cfg,
        Err(code) => return code,
    };
    let layout = settled_layout();
    mcp_outcome(resolute::cli::mcp_cmd::add(&layout, &cfg, name, &spec))
}

fn cmd_mcp_remove(args: &[&str]) -> ExitCode {
    let [name] = args else {
        eprintln!("usage: resolute mcp remove <name>");
        return Exit::General.into();
    };
    let cfg = match mcp_config() {
        Ok(cfg) => cfg,
        Err(code) => return code,
    };
    let layout = settled_layout();
    mcp_outcome(resolute::cli::mcp_cmd::remove(&layout, &cfg, name))
}

fn cmd_mcp_status(args: &[&str], json: bool) -> ExitCode {
    let name = match args {
        [] => None,
        [name] => Some(*name),
        _ => {
            eprintln!("usage: resolute mcp status [<name>]");
            return Exit::General.into();
        }
    };
    let cfg = match mcp_config() {
        Ok(cfg) => cfg,
        Err(code) => return code,
    };
    match json {
        true => mcp_document(resolute::cli::mcp_cmd::servers_document(&cfg, name)),
        false => mcp_outcome(resolute::cli::mcp_cmd::client_status(&cfg, name)),
    }
}

fn mcp_document(
    answer: Result<(serde_json::Value, bool), resolute::cli::mcp_cmd::Outcome>,
) -> ExitCode {
    match answer {
        Ok((document, all_connected)) => {
            println!("{document}");
            match all_connected {
                true => ExitCode::SUCCESS,
                false => Exit::General.into(),
            }
        }
        Err(refused) => mcp_outcome(refused),
    }
}

fn cmd_mcp_auth(args: &[&str]) -> ExitCode {
    let [name] = args else {
        eprintln!("usage: resolute mcp auth <name>");
        return Exit::General.into();
    };
    let cwd = std::env::current_dir().unwrap_or_default();
    let cfg = match config::load_for_cwd(&cwd) {
        Ok(cfg) => cfg,
        Err(_) => {
            return Exit::Config.into();
        }
    };
    let layout = settled_layout();
    let mut read = |prompt: &str| -> std::io::Result<Option<String>> { read_secret_line(prompt) };
    let outcome = resolute::cli::mcp_cmd::auth(&layout, &cfg, name, &mut read);
    if outcome.ok {
        print!("{}", outcome.text);
        ExitCode::SUCCESS
    } else {
        eprint!("{}", outcome.text);
        Exit::General.into()
    }
}

fn read_secret_line(prompt: &str) -> std::io::Result<Option<String>> {
    resolute::cli::secret::read_hidden_line(prompt)
}

fn cmd_mcp_list(json: bool) -> ExitCode {
    let cwd = std::env::current_dir().unwrap_or_default();
    let cfg = match config::load_for_cwd(&cwd) {
        Ok(cfg) => cfg,
        Err(_) => {
            return Exit::Config.into();
        }
    };
    if json {
        return mcp_document(resolute::cli::mcp_cmd::servers_document(&cfg, None));
    }
    let servers = resolute::cli::mcp_cmd::list(&cfg);
    print!("{}", resolute::cli::mcp_cmd::render_list(&servers));
    if servers.iter().any(|s| !s.connected) {
        return Exit::General.into();
    }
    ExitCode::SUCCESS
}

fn cmd_doctor(args: &[&str]) -> ExitCode {
    use resolute::cli::doctor;

    if args.first() == Some(&"--landlock") {
        if args.len() > 1 {
            eprintln!("usage: resolute doctor --landlock\n`--landlock` takes no other argument; it only answers whether Landlock confines tool files on this host.");
            return Exit::General.into();
        }
        let (said, holds) = doctor::landlock_answer(resolute::sandbox::landlock::abi());
        println!("{said}");
        return if holds { Exit::Success } else { Exit::Sandbox }.into();
    }
    let mut json = false;
    let mut fix = false;
    for arg in args {
        match *arg {
            "--json" => json = true,
            "--fix" => fix = true,
            other => {
                eprintln!("usage: resolute doctor [--json] [--fix] | doctor --landlock\nunexpected argument `{other}`");
                return Exit::General.into();
            }
        }
    }

    if json && fix {
        eprintln!(
            "`--fix` with `--json` is refused. Run `resolute doctor --fix`, then `resolute doctor --json`."
        );
        return Exit::General.into();
    }

    let layout = settled_layout();
    let cwd = std::env::current_dir().unwrap_or_default();
    let loaded = config::load_for_cwd(&cwd);
    let survey = resolute::install::requirements::Survey::probe(layout.root());
    let probe = doctor::Host {
        layout: &layout,
        config: loaded.as_ref().ok(),
    };
    let env = doctor::Env {
        layout: &layout,
        project_root: &cwd,
        config: loaded.as_ref(),
        survey: &survey,
        probe: &probe,
    };

    let results = doctor::run(&env);

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&doctor::bundle(&env, &results)).unwrap_or_default()
        );
        return doctor::exit(&results).into();
    }

    print!("{}", doctor::render(&results));

    if fix {
        let repairs = doctor::apply_fixes(&env, &results);
        if repairs.is_empty() {
            println!("\nNothing to fix.");
        } else {
            println!();
            for repair in &repairs {
                println!(
                    "  {} {}: {}",
                    if repair.repaired { "[fixed]" } else { "[    ]" },
                    repair.check,
                    repair.outcome
                );
            }
            println!("\n{}", doctor::NEVER_AUTO_CLEANS);
            if repairs.iter().any(|repair| repair.repaired) {
                return doctor::exit(&doctor::run(&env)).into();
            }
        }
    }

    doctor::exit(&results).into()
}

fn cmd_update_check() -> ExitCode {
    match std::env::current_exe().map_err(|why| why.to_string()).and_then(|exe| resolute::update::apply::recover_unconfirmed(&exe)) {
        Ok(resolute::update::apply::Recovery::Restored(said)) | Err(said) => { eprintln!("{said}"); return Exit::General.into(); }
        Ok(resolute::update::apply::Recovery::Checking) => { eprintln!("Another update is still checking this installation. Retry when it finishes."); return Exit::General.into(); }
        Ok(resolute::update::apply::Recovery::Notice(said)) => eprintln!("{said}"),
        Ok(_) => {}
    }
    let location = resolute::update::release::compiled_location();
    let epoch = resolute::events::clock::epoch_from_iso8601(&resolute::events::clock::now_iso8601()).unwrap_or(0);
    let result = resolute::daemon::updates::check_and_record(&home_root(), &mut resolute::update::release::Https, location.as_deref(), resolute::cli::version_cmd::version(), epoch, true);
    match &result {
        resolute::update::CheckResult::Unanswered { .. } => {
            eprintln!("{}", result.message());
            Exit::Network.into()
        }
        _ => {
            println!("{}", result.message());
            ExitCode::SUCCESS
        }
    }
}

fn cmd_update(rest: &[&str]) -> ExitCode {
    let refused = |code: Exit, said: String, concerns: Option<&str>| -> ExitCode {
        eprintln!("{}. The manual explains update repair under \"When a signed release cannot be installed\".", said.trim_end_matches('.'));
        let recorded = match concerns {
            Some(version) => resolute::daemon::updates::record_failure_of(&home_root(), version, &said),
            None => resolute::daemon::updates::record_outcome(&home_root(), false, &said),
        };
        if let Err(why) = recorded {
            eprintln!("The page was not told this: the update record could not be written ({why}).");
        }
        code.into()
    };
    let yes = match rest {
        [] => false,
        ["--yes"] => true,
        _ => {
            eprintln!("usage: resolute update [--yes] | resolute update check");
            return Exit::General.into();
        }
    };
    match std::env::current_exe().map_err(|why| why.to_string()).and_then(|exe| resolute::update::apply::recover_unconfirmed(&exe)) {
        Ok(resolute::update::apply::Recovery::Restored(said)) => {
            let held = resolute::daemon::updates::known_releases(&home_root());
            let concerns = held.failed_version.filter(|_| held.outcome.as_deref() == Some(said.trim()));
            return refused(Exit::General, said, concerns.as_deref());
        }
        Ok(resolute::update::apply::Recovery::Checking) => { eprintln!("Another update is still checking this installation. Retry when it finishes."); return Exit::General.into(); }
        Err(why) => return refused(Exit::General, why, None),
        Ok(resolute::update::apply::Recovery::Notice(said)) => eprintln!("{said}"),
        Ok(_) => {}
    }
    let current = resolute::cli::version_cmd::version();
    let Some(location) = resolute::update::release::compiled_location() else {
        return refused(Exit::General, resolute::update::CheckResult::NoLocation.message(), None);
    };
    let key = resolute::security::signing::embedded_key();
    if key == resolute::security::signing::PublicKey::Absent {
        return refused(Exit::General, resolute::security::signing::NO_KEY_MESSAGE.to_string(), None);
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(why) => {
            return refused(Exit::General, format!("Which file this binary runs from cannot be read ({why}), so there is nothing to replace."), None);
        }
    };
    let mut source = resolute::update::release::Https;
    let latest = match resolute::update::release::latest(&mut source, &location) {
        Ok(latest) => latest,
        Err(why) => {
            return refused(Exit::Network, resolute::update::CheckResult::Unanswered { why }.message(), None);
        }
    };
    if resolute::update::release::is_newer(&latest, current) != Some(true) {
        println!("{}", resolute::update::CheckResult::UpToDate { current: current.to_string() }.message());
        return ExitCode::SUCCESS;
    }
    let (cfg, home) = match load_daemon_context() {
        Ok(pair) => pair,
        Err(code) => return code,
    };
    let settings = resolute::daemon::DaemonSettings::from_config(&cfg, &home);
    let (working, unread) = resolute::cli::team_cmd::turns_still_working(&settings.layout, None);
    if !working.is_empty() || !unread.is_empty() {
        let mut said = String::new();
        if !working.is_empty() {
            said.push_str(&format!("These sessions are in a turn, and a restart would cut it off: {}. ", working.join(", ")));
        }
        if !unread.is_empty() {
            said.push_str(&format!("These session logs could not be read, so whether they are working cannot be told: {}. ", unread.join("; ")));
        }
        return refused(Exit::General, format!("{said}Nothing was downloaded. Run `resolute update` again when they have finished."), Some(latest.as_str()));
    }
    if !yes {
        let question = format!("Version {latest} is available (this is {current}). Install it now?");
        let mut prompt = resolute::setup::prompt::Terminal::stdio();
        match resolute::setup::prompt::Prompt::confirm(&mut prompt, &question, false) {
            Ok(true) => {}
            Ok(false) => {
                println!("Nothing was installed.");
                return ExitCode::SUCCESS;
            }
            Err(why) => {
                return refused(Exit::General, format!("The question could not be asked ({why}). `resolute update --yes` installs without asking."), Some(latest.as_str()));
            }
        }
    }
    println!("Downloading Resolute {latest}");
    let fetched = match resolute::update::release::fetch_release_for_install(&mut source, &location, &latest, resolute::update::release::this_target(), &exe, &cfg, settings.layout.root()) {
        Ok(fetched) => fetched,
        Err(why) => {
            return refused(Exit::General, why, Some(latest.as_str()));
        }
    };
    let key = match resolute::security::signing::with_signature_metadata(&key, &fetched.signature) {
        Ok(key) => key,
        Err(why) => return refused(Exit::General, why, Some(latest.as_str())),
    };
    if let Err(why) = resolute::security::signing::remember_revocations(settings.layout.root(), &key) { return refused(Exit::General, why, Some(latest.as_str())); }
    let key = match resolute::security::signing::keys_at(settings.layout.root(), &key) {
        Ok(key) => key,
        Err(why) => return refused(Exit::General, why, Some(latest.as_str())),
    };
    let used = match resolute::update::release::verify_release(&fetched, &key) {
        Ok(key) => key,
        Err(why) => return refused(Exit::General, why, Some(latest.as_str())),
    };
    println!("Verified the signature with signing key {used}. Installing.");
    let mut service = resolute::update::service::Installed {
        layout: settings.layout.clone(),
        home,
        exe: exe.clone(),
        stop_within: std::time::Duration::from_secs(settings.shutdown_grace_secs + 15),
    };
    match resolute::update::apply::install_release(&exe, &fetched, &mut service, resolute::update::apply::ALIVE_WITHIN) {
        Ok(resolute::update::apply::Applied::Installed { version, restarted }) => {
            let said = format!(
                "Resolute {version} is installed{}. The previous binary is kept as {}.",
                if restarted { " and the daemon runs it" } else { "" },
                resolute::update::apply::previous_of(&exe).display()
            );
            println!("{said}");
            if let Err(why) = resolute::daemon::updates::record_outcome(&home_root(), true, &said) {
                eprintln!("The page was not told this: the update record could not be written ({why}).");
            }
            ExitCode::SUCCESS
        }
        Ok(resolute::update::apply::Applied::AlreadyInstalled { version }) => {
            let said = format!("Resolute {version} was already installed by another update, so nothing was replaced.");
            println!("{said}");
            if let Err(why) = resolute::daemon::updates::record_outcome(&home_root(), true, &said) {
                eprintln!("The page was not told this: the update record could not be written ({why}).");
            }
            ExitCode::SUCCESS
        }
        Ok(resolute::update::apply::Applied::RolledBack { version, why }) => {
            refused(Exit::General, format!("Resolute {version} did not come alive ({why}), so {current} was put back."), Some(version.as_str()))
        }
        Err(why) => refused(Exit::General, why, Some(latest.as_str())),
    }
}

fn cmd_config_check() -> ExitCode {
    let path = config_to_write();

    let held = match loader_notices() {
        Ok(held) => held,
        Err(code) => return code,
    };

    let body = match std::fs::read_to_string(&path) {
        Ok(body) => Some(body),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => {
            eprintln!("error: cannot read {}: {err}", path.display());
            return ExitCode::FAILURE;
        }
    };
    let Some(body) = body else {
        let elsewhere = layers_read_besides_the_user_file();
        if held == 0 && !elsewhere.is_empty() {
            println!(
                "Config: no configuration file at {} (nothing to correct). Also in force: {}. Values: resolute config show",
                path.display(),
                elsewhere.iter().map(|file| file.display().to_string()).collect::<Vec<_>>().join(", ")
            );
            return ExitCode::SUCCESS;
        }
        let (verdict, code) = config_check_verdict(held, true, &path, Held::Nowhere);
        match verdict {
            Verdict::Current(line) => println!("{line}"),
            Verdict::NotInForce(line) => eprintln!("{line}"),
            Verdict::Quiet => {}
        }
        return code;
    };

    let doc: toml_edit::DocumentMut = match body.parse() {
        Ok(doc) => doc,
        Err(err) => {
            eprintln!("error: {} is not valid TOML: {err}", path.display());
            return ExitCode::FAILURE;
        }
    };

    let findings = resolute::update::config_check::inspect(&doc);
    let mut prompt = resolute::setup::prompt::Terminal::stdio();
    let mut accepted = Vec::new();

    for finding in &findings {
        use resolute::setup::prompt::Prompt;

        let question = finding.prompt();
        let question = question.trim_end_matches(" [Y/n]");
        match prompt.confirm(question, true) {
            Ok(true) => accepted.push(finding),
            Ok(false) => {}
            Err(err) => {
                eprintln!("error: {err}");
                return ExitCode::FAILURE;
            }
        }
    }

    if !accepted.is_empty() {
        let policy = resolute::storage::perms::Policy::configured_for_operator();
        let written = resolute::storage::atomic::update(
            &path,
            policy,
            resolute::storage::perms::class_for_a_configuration(&path),
            |held| {
                let mut fresh: toml_edit::DocumentMut = held.parse().map_err(|err| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("{} is not valid TOML: {err}", path.display()),
                    )
                })?;
                use resolute::update::config_check::{Finding, add_missing};
                let mut applied = false;
                for finding in &accepted {
                    applied |= match finding {
                        Finding::Missing { key, default, .. } => add_missing(&mut fresh, key, default),
                    };
                }
                Ok((fresh.to_string(), applied))
            },
        );
        match written {
            Ok(true) => println!("Updated {}.", path.display()),
            Ok(false) => {}
            Err(err) => {
                eprintln!("error: cannot write {}: {err}", path.display());
                return ExitCode::FAILURE;
            }
        }
    }

    let (verdict, code) = config_check_verdict(held, findings.is_empty(), &path, Held::InTheFile);
    match verdict {
        Verdict::Current(line) => println!("{line}"),
        Verdict::NotInForce(line) => eprintln!("{line}"),
        Verdict::Quiet => {}
    }
    code
}

enum Verdict {
    Current(String),
    NotInForce(String),
    Quiet,
}

fn layers_read_besides_the_user_file() -> Vec<std::path::PathBuf> {
    let cwd = std::env::current_dir().unwrap_or_default();
    let paths = config::load::Paths::discover_under(&home_root(), &cwd);
    [config::value::Layer::System, config::value::Layer::Project]
        .into_iter()
        .filter_map(|layer| paths.config(layer))
        .filter(|file| file.is_file())
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Held {
    InTheFile,
    Nowhere,
}

fn config_check_verdict(
    held: usize,
    schema_is_current: bool,
    path: &std::path::Path,
    file: Held,
) -> (Verdict, ExitCode) {
    if held > 0 {
        let (named, each) = match held {
            1 => ("1 setting above is not in force.".to_string(), "it"),
            more => (
                format!("{more} settings above are not in force."),
                "them",
            ),
        };
        let where_to_go = match file {
            Held::InTheFile => format!(
                "Fix: correct or delete {each} in {}, then resolute config check",
                path.display()
            ),
            Held::Nowhere => format!(
                "Each warning names the file that set {each}. Fix: correct or delete {each} there, then resolute config check"
            ),
        };
        return (
            Verdict::NotInForce(format!("{named} {where_to_go}")),
            Exit::Config.into(),
        );
    }
    if file == Held::Nowhere {
        return (
            Verdict::Current(format!(
                "Config: no configuration file at {}; all settings at built-in defaults. Values: resolute config show. Write: resolute config set",
                path.display()
            )),
            ExitCode::SUCCESS,
        );
    }
    if schema_is_current {
        return (
            Verdict::Current(format!("Config is up to date ({}).", path.display())),
            ExitCode::SUCCESS,
        );
    }
    (Verdict::Quiet, ExitCode::SUCCESS)
}

fn loader_notices() -> Result<usize, ExitCode> {
    let cwd = std::env::current_dir().map_err(|err| {
        eprintln!("error: cannot determine the current directory: {err}");
        ExitCode::from(Exit::Config.code())
    })?;
    match config::load_for_cwd(&cwd) {
        Ok(cfg) => {
            let mut held = 0;
            for warning in cfg.warnings() {
                eprintln!("{warning}");
                held += 1;
            }
            for fault in resolute::hooks::runner::hook_faults(&cfg) {
                eprintln!("{fault}");
                held += 1;
            }
            for fault in resolute::cli::providers::endpoint_faults(&cfg) {
                eprintln!("{fault}");
                held += 1;
            }
            for fault in resolute::sandbox::grants::unreadable_rows(&cfg) {
                eprintln!("{fault}");
                held += 1;
            }
            for (_, fault) in resolute::mcp::broker::rule_faults(&cfg) {
                eprintln!("{fault}");
                held += 1;
            }
            for fault in resolute::mcp::stdio::configured_with_faults(&cfg).1 {
                eprintln!("MCP server `{}`: {}", fault.name, fault.reason);
                held += 1;
            }
            Ok(held)
        }
        Err(_) => {
            Err(ExitCode::from(Exit::Config.code()))
        }
    }
}

fn cmd_usage(args: &[&str]) -> ExitCode {
    let layout = settled_layout();
    let cwd = std::env::current_dir().unwrap_or_default();
    let cfg = config::load_for_cwd(&cwd).ok();
    let out = resolute::cli::usage_cmd::run(&layout, cfg.as_ref(), args);
    for line in &out.lines {
        if out.ok {
            println!("{line}");
        } else {
            eprintln!("{line}");
        }
    }
    if out.ok {
        ExitCode::SUCCESS
    } else {
        out.failure_exit.into()
    }
}

fn cmd_canary(args: &[&str], json: bool) -> ExitCode {
    let settings = resolute::cli::display_redaction::display_configuration();
    let layout = resolute::storage::Layout::at(home_root()).as_configured(settings.as_ref().ok());
    let policy = settings
        .ok()
        .and_then(|cfg| {
            resolute::storage::perms::Policy::from_config(
                cfg.get("file_permissions").and_then(|e| e.node.as_str()),
            )
            .ok()
        })
        .unwrap_or_default();

    if json {
        let all = match resolute::cli::canary_cmd::listing_asked_for(args) {
            Ok(all) => all,
            Err(Some(verb)) => {
                return resolute::cli::json_not_printed(&format!("canary {verb}"), "`canary list`");
            }
            Err(None) => {
                eprintln!("{}", resolute::cli::canary_cmd::USAGE);
                return Exit::General.into();
            }
        };
        let (answer, display_failed) = resolute::cli::canary_cmd::canaries_document(&layout, all);
        let listed = match answer {
            Ok(document) => {
                println!("{document}");
                true
            }
            Err(said) => {
                eprintln!("{said}");
                false
            }
        };
        if display_failed {
            eprintln!("{}", resolute::cli::display_redaction::DISPLAY_REDACTION_WARNING);
        }
        return match listed && !display_failed {
            true => ExitCode::SUCCESS,
            false => Exit::General.into(),
        };
    }
    let out = resolute::cli::canary_cmd::run(&layout, policy, args);
    for line in &out.lines {
        if out.ok {
            println!("{line}");
        } else {
            eprintln!("{line}");
        }
    }
    if out.ok {
        ExitCode::SUCCESS
    } else {
        Exit::General.into()
    }
}

fn cmd_mcp_relay(args: &[&str]) -> ExitCode {
    use resolute::cli::mcp_cmd;

    let layout = settled_layout();
    let cwd = std::env::current_dir().unwrap_or_default();
    let cfg = match config::load_for_cwd(&cwd) {
        Ok(cfg) => cfg,
        Err(_) => {
            return Exit::Config.into();
        }
    };
    let config_path = layout.config();

    let outcome = match args {
        ["list"] | [] => mcp_cmd::relay_list(&cfg),
        ["enable", id] => mcp_cmd::relay_set_enabled(&config_path, &cfg, id, true),
        ["disable", id] => mcp_cmd::relay_set_enabled(&config_path, &cfg, id, false),
        ["status"] => mcp_cmd::relay_status(&cfg),
        ["test", id] => mcp_cmd::relay_test(&cfg, id),
        _ => mcp_cmd::Outcome {
            text: mcp_cmd::RELAY_USAGE.to_string(),
            ok: false,
        },
    };
    if outcome.ok {
        print!("{}", outcome.text);
        ExitCode::SUCCESS
    } else {
        eprintln!("{}", outcome.text);
        Exit::General.into()
    }
}

fn cmd_mcp_server(action: &str) -> ExitCode {
    use resolute::cli::mcp_cmd;

    let layout = settled_layout();
    let client = match action {
        "status" | "clients" => match resolute::cli::client::Client::connect_if_running(&layout.socket()) {
            Ok(Some(client)) => std::sync::Arc::new(client),
            Ok(None) => {
                if action == "status" {
                    let cfg = match resolute::config::load_for_the_daemon(layout.root()) {
                        Ok(cfg) => cfg,
                        Err(why) => { eprintln!("MCP server: no daemon is running; configured transports could not be read: {why}"); return Exit::Config.into(); }
                    };
                    let settings = resolute::mcp::provider::Settings::from_config(&cfg, &layout);
                    println!("{}", mcp_cmd::render_status(&serde_json::json!({ "running": false, "daemon_running": false, "enabled": settings.enabled, "transports": settings.transports.iter().map(|transport| transport.as_str()).collect::<Vec<_>>() })));
                } else {
                    println!("MCP server: not running (no daemon is running).");
                }
                return ExitCode::SUCCESS;
            }
            Err(why) => {
                eprintln!("MCP server: cannot tell whether it is running. {why}");
                return Exit::General.into();
            }
        },
        _ => match daemon_client() {
            Ok(client) => client,
            Err(code) => return code,
        },
    };

    let outcome = match action {
        "start" => mcp_cmd::start(&client),
        "stop" => mcp_cmd::stop(&client),
        "status" => mcp_cmd::status(&client),
        "clients" => mcp_cmd::clients(&client),
        other => mcp_cmd::Outcome {
            text: format!("`{other}` is not an mcp server action.\n{}", mcp_cmd::USAGE),
            ok: false,
        },
    };
    report(outcome)
}

fn cmd_mcp_network(args: &[&str]) -> ExitCode {
    use std::io::Write;
    let (action, value) = match args {
        [] => ("list".to_string(), String::new()),
        [action @ ("list" | "connections" | "enable" | "disable")] => (action.to_string(), String::new()),
        ["plain", "on"] => ("plain_prompt".to_string(), String::new()),
        ["plain", "off"] => ("plain_disable".to_string(), String::new()),
        [action @ ("approve" | "pair_key"), token, argument] => (action.to_string(), format!("{token} {argument}")),
        [action @ ("disconnect" | "release" | "revoke" | "unpair_key" | "unblock" | "add_interface" | "remove_interface" | "add_range" | "remove_range"), value] => (action.to_string(), value.to_string()),
        _ => { eprintln!("{}", resolute::cli::mcp_cmd::USAGE); return Exit::General.into(); }
    };
    let client = match daemon_client() { Ok(client) => client, Err(code) => return code };
    let request = |action: &str, value: &str| {
        let message = resolute::daemon::protocol::ClientMessage::McpNetwork { action: action.into(), value: value.into() };
        client.request(&message, |frame| match frame { resolute::daemon::protocol::ServerMessage::Reply { data } => Some(Ok(data.clone())), _ => None })
    };
    let (action, value) = if action == "plain_prompt" {
        let warning = match request("plain_warning", "") {
            Ok(warning) => warning,
            Err(why) => { eprintln!("{why}"); return Exit::General.into(); }
        };
        let Some((text, nonce)) = warning.get("warning").and_then(serde_json::Value::as_str).zip(warning.get("nonce").and_then(serde_json::Value::as_str)) else {
            eprintln!("The daemon did not provide the plain-connection warning and confirmation challenge. Run resolute doctor before retrying. {}", resolute::mcp::admission::MANUAL);
            return Exit::General.into();
        };
        eprintln!("{text}");
        eprint!("Type yes to enable plain MCP connections: ");
        let _ = std::io::stderr().flush();
        let mut answer = String::new();
        if std::io::stdin().read_line(&mut answer).is_err() || answer.trim() != "yes" {
            eprintln!("Plain MCP access was not enabled. Run this command again only when you intend to confirm the warning. {}", resolute::mcp::admission::MANUAL);
            return Exit::General.into();
        }
        ("plain_confirm".to_string(), nonce.to_string())
    } else { (action, value) };
    match request(&action, &value) {
        Ok(data) => { println!("{}", serde_json::to_string_pretty(&data).unwrap_or_default()); ExitCode::SUCCESS },
        Err(why) => { eprintln!("{why}"); Exit::General.into() },
    }
}

fn cmd_mcp_token(args: &[&str]) -> ExitCode {
    use resolute::cli::mcp_cmd;

    let layout = settled_layout();
    let policy = match config::load_for_cwd(&std::env::current_dir().unwrap_or_default()) {
        Ok(cfg) => resolute::storage::perms::Policy::from_config(
            cfg.get("file_permissions").and_then(|e| e.node.as_str()),
        )
        .unwrap_or_default(),
        Err(_) => resolute::storage::perms::Policy::default(),
    };

    let (outcome, changed) = match args {
        ["generate", rest @ ..] => (mcp_cmd::token_generate(&layout, policy, rest), true),
        ["rotate", id] => (mcp_cmd::token_rotate(&layout, policy, id), true),
        ["revoke", id] => (mcp_cmd::token_revoke(&layout, policy, id), true),
        ["list"] => (mcp_cmd::token_list(&layout), false),
        _ => (
            mcp_cmd::Outcome {
                text: mcp_cmd::USAGE.to_string(),
                ok: false,
            },
            false,
        ),
    };

    if changed {
        match mcp_cmd::notify_daemon(&layout.socket()) {
            Ok(Some(dropped)) if dropped > 0 => {
                println!("Disconnected {dropped} client(s) using a token that no longer exists.");
            }
            Ok(_) => {}
            Err(why) => {
                println!("{}", outcome.text.trim_end());
                eprintln!(
                    "The running daemon did not reload its tokens ({why}), so a client \
                     connected with a token that no longer exists may still be connected. \
                     Restart the daemon with `resolute daemon stop` then `resolute daemon start`."
                );
                return Exit::General.into();
            }
        }
    }
    report(outcome)
}

fn cmd_mcp_serve() -> ExitCode {
    let layout = settled_layout();
    let (cfg, home) = match load_daemon_context() {
        Ok(pair) => pair,
        Err(code) => return code,
    };
    let settings = resolute::mcp::provider::Settings::from_config(
        &cfg,
        &resolute::storage::Layout::at(&home).as_configured(Some(&cfg)),
    );
    let _ = layout;
    report(resolute::cli::mcp_cmd::serve_stdio(&settings.unix_socket))
}

fn report(outcome: resolute::cli::mcp_cmd::Outcome) -> ExitCode {
    if outcome.ok {
        if !outcome.text.is_empty() {
            println!("{}", outcome.text.trim_end());
        }
        ExitCode::SUCCESS
    } else {
        eprintln!("{}", outcome.text.trim_end());
        Exit::General.into()
    }
}

fn settled_layout() -> resolute::storage::Layout {
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let held = config::load_for_cwd(&cwd).ok();
    resolute::storage::Layout::at(home_root()).as_configured(held.as_ref())
}

fn home_root() -> std::path::PathBuf {
    if let Some(layout) = resolute::storage::Layout::held_by_this_process() { return layout.root().to_path_buf(); }
    match resolute::storage::Layout::try_of_this_operator() {
        Ok(layout) => layout.root().to_path_buf(),
        Err(why) => { eprintln!("{why}"); std::process::exit(i32::from(Exit::Config.code())); }
    }
}

fn config_to_write() -> std::path::PathBuf {
    std::env::var_os(resolute::config::load::CONFIG_OVERRIDE_VAR)
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| resolute::storage::Layout::at(home_root()).config())
}

fn cmd_config_defaults() -> ExitCode {
    let out = config::schema::declared_listing();
    print!("{out}");
    ExitCode::SUCCESS
}

fn cmd_removal(result: Result<String, resolute::cli::Failure>) -> ExitCode {
    match result {
        Ok(out) => {
            print!("{out}");
            ExitCode::SUCCESS
        }
        Err(failure) => {
            eprintln!("{failure}");
            failure.exit.into()
        }
    }
}

fn cmd_contribution(result: Result<resolute::cli::contribution_cmd::Listing, String>) -> ExitCode {
    match result {
        Ok(listing) => {
            print!("{}", listing.text);
            match listing.unread {
                None => ExitCode::SUCCESS,
                Some(why) => {
                    eprintln!("{why}");
                    ExitCode::FAILURE
                }
            }
        }
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn said_not_a_command(group: &str, rest: &[&str]) {
    if let Some(said) = resolute::cli::help_cmd::not_a_command(group, rest) {
        eprintln!("{said}");
    }
}
