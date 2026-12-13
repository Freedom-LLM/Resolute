mod common;

use common::Fixture;

const WALL: &str = "usage: resolute run";

const PROBE: &str = "__probe_unknown__";

fn names_the_flag(text: &str, flag: &str) -> bool {
    let mut from = 0;
    while let Some(at) = text[from..].find(flag) {
        let at = from + at;
        let after = text[at + flag.len()..].chars().next();
        if !matches!(after, Some(c) if c.is_ascii_alphanumeric() || c == '-') {
            return true;
        }
        from = at + flag.len();
    }
    false
}

fn is_wall(text: &str) -> bool {
    text.contains(WALL)
}

fn names(text: &str, word: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
        .any(|token| token == word)
}

#[test]
fn an_unknown_command_is_the_control() {
    assert!(
        is_wall(resolute::cli::help_cmd::COMMANDS),
        "`is_wall` no longer recognizes the usage wall, so every assertion in \
         this file that says `not the wall` is vacuous"
    );

    let fixture = Fixture::new("cmdsurface-control");
    let run = fixture.cli(&["definitely-not-a-resolute-command"]);
    assert!(!run.ok, "an unknown command must not exit 0");
    assert!(
        run.all().contains("definitely-not-a-resolute-command"),
        "an unknown command must name itself:\n{}",
        run.all()
    );
}

#[test]
fn every_declared_command_is_routed() {
    let fixture = Fixture::new("cmdsurface-groups");
    let mut unrouted: Vec<String> = Vec::new();
    for group in resolute::cli::GROUPS {
        for command in group.commands {
            let run = fixture.cli(&[command, PROBE]);
            if is_wall(&run.all()) {
                unrouted.push(format!("{} ({})", command, group.name));
            }
        }
    }
    assert!(
        unrouted.is_empty(),
        "these commands are declared, `resolute help` prints them, and the \
         binary answers the top-level usage wall: {}",
        unrouted.join(", ")
    );
}

#[test]
fn every_declared_subcommand_is_offered() {
    let fixture = Fixture::new("cmdsurface-subs");
    let mut missing: Vec<String> = Vec::new();
    for (verb, subs) in resolute::cli::SUBCOMMANDS {
        let usage = fixture.cli(&[verb, PROBE]).all();
        for sub in *subs {
            if !names(&usage, sub) {
                missing.push(format!("{verb} {sub}"));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "the command surface enumerates these subcommands and the verb's own \
         usage does not name them: {}",
        missing.join(", ")
    );
}

#[test]
fn help_advertises_nothing_the_binary_refuses() {
    let fixture = Fixture::new("cmdsurface-help");
    let listing = fixture.cli(&["help"]);
    assert!(listing.ok, "resolute help must succeed:\n{}", listing.all());
    let mut lying: Vec<String> = Vec::new();
    for group in resolute::cli::GROUPS {
        for command in group.commands {
            if !names(&listing.stdout, command) {
                continue;
            }
            if is_wall(&fixture.cli(&[command, PROBE]).all()) {
                lying.push((*command).to_string());
            }
        }
    }
    assert!(
        lying.is_empty(),
        "`resolute help` names these and the binary refuses them: {}",
        lying.join(", ")
    );
}

#[test]
fn every_declared_slash_command_is_parsed() {
    const ELEVEN: &[&str] = &[
        "/model",
        "/mode",
        "/plan",
        "/context",
        "/skills",
        "/memory",
        "/hooks",
        "/prompt",
        "/scoreboard",
        "/end",
        "/unlock",
    ];
    let mut menu = resolute::cli::ui::statusbar::Menu::new(Vec::new(), Vec::new(), Vec::new());
    let mut unparsed: Vec<&str> = Vec::new();
    for command in ELEVEN {
        let effect = resolute::cli::slash::run(command, &mut menu, &[], &[]);
        if let resolute::cli::slash::Effect::Say(text) = &effect
            && text.contains("is not a command")
        {
            unparsed.push(command);
        }
    }
    assert!(
        unparsed.is_empty(),
        "these in-session commands are declared and the parser does not know them: {}",
        unparsed.join(", ")
    );
    let effect = resolute::cli::slash::run("/notacommand", &mut menu, &[], &[]);
    let resolute::cli::slash::Effect::Say(text) = effect else {
        panic!("an unknown slash command must be answered, not acted on");
    };
    assert!(
        text.contains("is not a command"),
        "the control did not produce the refusal the assertions above look for:\n{text}"
    );
}

#[test]
fn help_resolves_every_verb_the_binary_routes() {
    let fixture = Fixture::new("cmdsurface-help-verbs");
    let mut verbs: Vec<&str> = Vec::new();
    for line in resolute::cli::help_cmd::COMMANDS.lines() {
        for clause in line.trim_start_matches("usage: ").split(" | ") {
            if let Some(rest) = clause.trim().strip_prefix("resolute ")
                && let Some(verb) = rest.split_whitespace().next()
                && verb.chars().all(|c| c.is_ascii_lowercase() || c == '-')
                && !verbs.contains(&verb)
            {
                verbs.push(verb);
            }
        }
    }
    assert!(
        verbs.len() > 30,
        "the verb list did not parse; it found only {:?}",
        verbs
    );
    let mut unresolved: Vec<&str> = Vec::new();
    for verb in &verbs {
        if !fixture.cli(&["help", verb]).ok {
            unresolved.push(verb);
        }
    }
    assert!(
        unresolved.is_empty(),
        "`resolute help <command>` is meant to show detailed usage, and these \
         resolve to nothing: {}",
        unresolved.join(", ")
    );
    assert!(
        !fixture.cli(&["help", "notaverbatall"]).ok,
        "`resolute help` resolved a command that does not exist"
    );
}

#[test]
fn help_resolves_every_group_and_every_command() {
    let fixture = Fixture::new("cmdsurface-help3");
    let mut unresolved: Vec<String> = Vec::new();
    for group in resolute::cli::GROUPS {
        if !fixture.cli(&["help", group.name]).ok {
            unresolved.push(format!("group {}", group.name));
        }
        for command in group.commands {
            if !fixture.cli(&["help", command]).ok {
                unresolved.push(format!("command {command}"));
            }
        }
        for slash in group.in_session {
            if !fixture.cli(&["help", slash]).ok {
                unresolved.push(format!("slash {slash}"));
            }
        }
    }
    assert!(
        unresolved.is_empty(),
        "`resolute help <topic>` does not resolve: {}",
        unresolved.join(", ")
    );
}

#[test]
fn every_command_accepts_the_flags_that_apply_to_all_commands() {
    let fixture = Fixture::new("globals-accepted");
    let universal: Vec<&resolute::cli::GlobalFlag> = resolute::cli::GLOBAL_FLAGS
        .iter()
        .filter(|f| f.read_by == resolute::cli::Readers::EveryCommand)
        .collect();
    assert!(
        universal.len() >= 3,
        "the walk found {} flags said to apply to every command, which is too few to be reading the declaration at all",
        universal.len()
    );
    let config = fixture.home().join("config.toml");
    std::fs::write(&config, "[model]\nid = \"test/model\"\n").unwrap();

    let mut refused: Vec<String> = Vec::new();
    for group in resolute::cli::GROUPS {
        for command in group.commands {
            for flag in &universal {
                let mut args: Vec<String> = vec![flag.flag.to_string()];
                if flag.takes_value {
                    args.push(match flag.flag {
                        "--config" => config.display().to_string(),
                        _ => fixture.project().display().to_string(),
                    });
                }
                args.push((*command).to_string());
                let argv: Vec<&str> = args.iter().map(String::as_str).collect();
                let run = fixture.cli(&argv);
                if !run.ok && names_the_flag(&run.all(), flag.flag) {
                    refused.push(format!("{command} {}", flag.flag));
                }
            }
        }
    }
    assert!(
        refused.is_empty(),
        "these apply to all commands, and these refuse them: {}",
        refused.join(", ")
    );
}

#[test]
fn control_an_invented_global_flag_is_still_refused() {
    let fixture = Fixture::new("globals-control");
    let run = fixture.cli(&["--not-a-global", "sessions"]);
    assert!(
        !run.ok,
        "an invented global flag was accepted: {}",
        run.all()
    );
}

#[test]
fn json_either_produces_json_or_refuses_by_name() {
    let fixture = Fixture::new("globals-json");
    let mut lying: Vec<String> = Vec::new();
    for group in resolute::cli::GROUPS {
        for command in group.commands {
            if *command == "run" {
                continue;
            }
            let run = fixture.cli(&["--json", command]);
            if !resolute::cli::json_supported(command) {
                if run.ok || !run.all().contains("`--json`") {
                    lying.push(format!("{command}: silently accepted `--json`"));
                }
                continue;
            }
            let out = run.stdout.trim();
            if run.ok && !out.is_empty() && serde_json::from_str::<serde_json::Value>(out).is_err()
            {
                lying.push(format!(
                    "{command}: `--json` printed something that is not JSON"
                ));
            }
        }
    }
    assert!(lying.is_empty(), "{}", lying.join("\n"));
}

#[test]
fn json_coverage_may_only_grow() {
    let reading = resolute::cli::readers_of("--json");
    let named = match reading {
        resolute::cli::Readers::EveryCommand => Vec::new(),
        resolute::cli::Readers::These(held) => held.to_vec(),
    };
    assert!(
        named.len() >= 6,
        "`--json` is read by fewer commands than the six this walk holds: {named:?}"
    );
    for verb in ["run", "resume", "doctor", "usage", "sessions", "list"] {
        assert!(
            resolute::cli::json_supported(verb),
            "`{verb}` lost its `--json`"
        );
    }
}

#[test]
fn an_unknown_verb_names_itself_rather_than_printing_the_product() {
    let fixture = Fixture::new("globals-unknown");
    let run = fixture.cli(&["sesions"]);
    assert!(!run.ok);
    assert!(run.all().contains("sesions"), "{}", run.all());
    assert!(run.all().contains("sessions"), "{}", run.all());
    assert!(
        !is_wall(&run.all()),
        "the reply contains the full command usage instead of the requested response: {}",
        run.all()
    );
}

#[test]
fn config_and_project_change_which_config_is_read() {
    let fixture = Fixture::new("globals-effect");
    fixture.write_config("default_mode = \"deep-reasoning\"\n");

    let elsewhere = fixture.root.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let alt = elsewhere.join("other.toml");
    std::fs::write(&alt, "default_mode = \"rebel\"\n").unwrap();

    let other_project = fixture.root.join("other-project");
    std::fs::create_dir_all(other_project.join(".resolute")).unwrap();
    std::fs::write(
        other_project.join(".resolute/config.toml"),
        "default_mode = \"sentinel\"\n",
    )
    .unwrap();

    let plain = fixture.cli(&["config", "get", "default_mode"]);
    assert!(
        plain.stdout.contains("deep-reasoning"),
        "the baseline is not the user config: {}",
        plain.all()
    );

    let overridden = fixture.cli(&[
        "--config",
        alt.to_str().unwrap(),
        "config",
        "get",
        "default_mode",
    ]);
    assert!(
        overridden.stdout.contains("rebel"),
        "`--config` did not change which file was read: {}",
        overridden.all()
    );

    let elsewhere_project = fixture.cli(&[
        "--project",
        other_project.to_str().unwrap(),
        "config",
        "get",
        "default_mode",
    ]);
    assert!(
        elsewhere_project.stdout.contains("sentinel"),
        "`--project` did not change the project layer: {}",
        elsewhere_project.all()
    );

    let missing = fixture.cli(&[
        "--config",
        "/nowhere/at/all.toml",
        "config",
        "get",
        "default_mode",
    ]);
    assert!(
        !missing.ok,
        "a missing --config file was accepted: {}",
        missing.all()
    );
    let missing_project =
        fixture.cli(&["--project", "/nowhere/at/all", "config", "get", "model.id"]);
    assert!(
        !missing_project.ok,
        "a missing --project directory was accepted: {}",
        missing_project.all()
    );
}

#[test]
fn the_binary_denies_no_verb_it_advertises() {
    let fixture = Fixture::new("cmdsurface-no-denial");
    let mut denied: Vec<String> = Vec::new();
    let mut checked = 0;
    for verb in advertised_verbs() {
        let run = fixture.cli(&[verb]);
        let text = format!("{}{}", run.stdout, run.stderr);
        if text.contains("is not a command") {
            denied.push(format!(
                "`resolute {verb}` -> {}",
                text.trim().lines().next().unwrap_or("")
            ));
        }
        checked += 1;
    }
    assert!(checked > 30, "the verb list did not parse; {checked} verbs");
    assert!(
        denied.is_empty(),
        "the binary advertises these commands and then denies them:\n  {}",
        denied.join("\n  ")
    );
    let unknown = fixture.cli(&["notaverbatall"]);
    let unknown_text = format!("{}{}", unknown.stdout, unknown.stderr);
    assert!(
        unknown_text.contains("is not a command"),
        "an unrouted verb was not denied, so the scan above proves nothing: {unknown_text}"
    );
    assert!(!unknown.ok, "an unrouted verb exited successfully");
}

#[test]
fn known_command_covers_every_verb_the_usage_wall_names() {
    let missing: Vec<&str> = advertised_verbs()
        .into_iter()
        .filter(|verb| !resolute::cli::known_command(verb))
        .collect();
    assert!(
        missing.is_empty(),
        "the usage wall names these and `known_command` denies them: {}",
        missing.join(", ")
    );
    assert!(!resolute::cli::known_command("notaverbatall"));
    assert!(!resolute::cli::known_command(""));
}

fn advertised_verbs() -> Vec<&'static str> {
    let mut verbs: Vec<&str> = Vec::new();
    for line in resolute::cli::help_cmd::COMMANDS.lines() {
        for clause in line.trim_start_matches("usage: ").split(" | ") {
            if let Some(rest) = clause.trim().strip_prefix("resolute ")
                && let Some(verb) = rest.split_whitespace().next()
                && verb.chars().all(|c| c.is_ascii_lowercase() || c == '-')
                && !verbs.contains(&verb)
            {
                verbs.push(verb);
            }
        }
    }
    verbs
}

fn body_of(source: &str, signature: &str) -> String {
    let at = source
        .find(signature)
        .unwrap_or_else(|| panic!("`{signature}` is the entry point this walk reads"));
    let rest = &source[at..];
    let end = rest
        .find("\n}\n")
        .map(|found| found + 2)
        .unwrap_or(rest.len());
    rest[..end].to_string()
}

#[test]
fn the_sessions_command_names_the_daemon_ask_ahead_of_either_render() {
    let source = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/main.rs"),
    )
    .expect("the entry point to read");
    let body = body_of(&source, "fn cmd_sessions(");

    let asks = body
        .find("ClientMessage::List")
        .expect("the sessions command asks a running daemon what it holds");
    for renderer in [
        "sessions_cmd::listing_and_whether_it_is_whole(",
        "sessions_cmd::json_listing_and_whether_it_is_whole(",
    ] {
        let at = body
            .find(renderer)
            .unwrap_or_else(|| panic!("the sessions command renders through `{renderer}`"));
        assert!(
            asks < at,
            "`{renderer}` runs before the daemon is asked, so this rendering answers \
             out of the files on disk while the other answers out of the sessions the \
             daemon is holding, and one command gives two answers"
        );
    }

    for shared in [
        "sessions_cmd::rows_the_daemon_holds(",
        "sessions_cmd::sessions_table(",
        "sessions_cmd::sessions_document(",
    ] {
        assert!(
            body.contains(shared),
            "the sessions the daemon holds do not reach `{shared}`, so that rendering \
             has an idea of the list that the other does not share"
        );
    }
}

#[test]
fn control_the_walk_reads_one_function_body() {
    let source = "fn a() {\n    one\n}\n\nfn b() {\n    two\n}\n";
    let body = body_of(source, "fn a(");
    assert!(body.contains("one"));
    assert!(
        !body.contains("two"),
        "the walk reads past the function it was pointed at, so a rule about one \
         command would be answered by another"
    );
}

#[test]
fn every_declared_subcommand_is_one_the_binary_answers() {
    let fixture = Fixture::new("cmdsurface-answers");
    let mut refused: Vec<String> = Vec::new();
    let mut misdirected: Vec<String> = Vec::new();
    for (verb, subs) in resolute::cli::SUBCOMMANDS {
        for sub in *subs {
            let said = fixture.cli(&[verb, sub]).all();
            if said.contains("is not a shell command") {
                refused.push(format!("{verb} {sub}"));
                continue;
            }
            if said.contains("usage:") && !names(&said, sub) {
                misdirected.push(format!("{verb} {sub}"));
            }
        }
    }
    assert!(
        refused.is_empty(),
        "the command surface names these and the binary refuses them outright, so \
         the help offers an operator something it will not do: {}",
        refused.join(", ")
    );
    assert!(
        misdirected.is_empty(),
        "the command surface names these and the binary answers with a usage that \
         names something else, so an operator is told how to run a command they did \
         not ask about: {}",
        misdirected.join(", ")
    );
}

#[test]
fn every_flag_the_help_offers_is_read_by_something() {
    for flag in resolute::cli::GLOBAL_FLAGS {
        let reading = flag.read_by.which_commands();
        assert!(
            !reading.is_empty(),
            "`{}` is offered in the help and no command reads it, so an operator who \
             types it has typed nothing",
            flag.flag
        );
    }
}

#[test]
fn the_help_says_which_commands_read_each_flag() {
    let fixture = Fixture::new("globals-readers");
    let listing = fixture.cli(&["help"]);
    assert!(listing.ok, "resolute help must succeed:\n{}", listing.all());
    for flag in resolute::cli::GLOBAL_FLAGS {
        let reading = flag.read_by.which_commands();
        assert!(
            listing.stdout.contains(&format!("read by {reading}")),
            "the help offers `{}` without saying which commands read it, so a flag \
             three commands take reads as one every command takes:\n{}",
            flag.flag,
            listing.stdout
        );
    }
}

#[test]
fn the_commands_a_refusal_names_are_the_ones_the_help_names() {
    let fixture = Fixture::new("globals-agree");
    for flag in resolute::cli::GLOBAL_FLAGS {
        let resolute::cli::Readers::These(named) = flag.read_by else {
            continue;
        };
        let stranger = advertised_verbs()
            .into_iter()
            .find(|verb| !named.contains(verb))
            .expect("a command that does not read this flag");
        let said = fixture.cli(&[stranger, flag.flag]).all();
        assert!(
            said.contains(&named.join(", ")),
            "`{}` is refused by `{stranger}` without naming the commands that do \
             read it, so the refusal and the help answer differently:\n{said}",
            flag.flag
        );
    }
}

#[test]
fn every_subcommand_is_named_by_its_group() {
    let fixture = Fixture::new("cmdsurface-groups");
    let mut missing: Vec<String> = Vec::new();
    for (verb, subs) in resolute::cli::SUBCOMMANDS {
        let Some(group) = resolute::cli::GROUPS
            .iter()
            .find(|group| group.commands.contains(verb))
        else {
            missing.push(format!("{verb} belongs to no group"));
            continue;
        };
        let said = fixture.cli(&["help", group.name]).all();
        for sub in *subs {
            if !names(&said, sub) {
                missing.push(format!("help {} omits {verb} {sub}", group.name));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "the full list of a group's commands is where an operator is sent for one, \
         and these are not on it: {}",
        missing.join(", ")
    );
}

#[test]
fn the_listing_shows_how_to_type_every_subcommand() {
    let fixture = Fixture::new("cmdsurface-listing");
    let listing = fixture.cli(&["help"]);
    assert!(listing.ok, "resolute help must succeed:\n{}", listing.all());
    assert!(
        listing.stdout.contains("Every command and how to type it"),
        "the listing does not say it is whole:\n{}",
        listing.stdout
    );

    let mut checked = 0;
    let mut absent = Vec::new();
    for (verb, subs) in resolute::cli::SUBCOMMANDS {
        for sub in *subs {
            checked += 1;
            if !listing
                .stdout
                .lines()
                .any(|line| line.contains(&format!("resolute {verb}")) && names(line, sub))
            {
                absent.push(format!("{verb} {sub}"));
            }
        }
    }
    assert!(checked > 20, "control: only {checked} subcommands were found to look for");
    assert!(
        absent.is_empty(),
        "`resolute help` says it shows every command and leaves these out: {absent:?}"
    );
}

#[test]
fn every_listing_that_reads_json_answers_with_a_document_of_its_rows() {
    let fixture = Fixture::new("globals-json-rows");
    let document = |args: &[&str], field: &str| {
        let run = fixture.cli(args);
        assert!(run.ok, "`resolute {}` failed: {}", args.join(" "), run.all());
        let value: serde_json::Value = serde_json::from_str(run.stdout.trim()).unwrap_or_else(|e| {
            panic!("`resolute {}` printed something that is not JSON ({e}):\n{}", args.join(" "), run.stdout)
        });
        assert!(
            value.get(field).is_some(),
            "`resolute {}` answered without `{field}`: {value}",
            args.join(" ")
        );
        value
    };

    assert_eq!(
        document(&["--json", "version"], "version")["version"],
        env!("CARGO_PKG_VERSION")
    );
    document(&["version", "--build-info", "--json"], "build_env_hash");
    let hooks = document(&["--json", "hooks"], "builtin");
    assert!(hooks["builtin"].as_array().is_some_and(|rows| !rows.is_empty()), "{hooks}");
    assert_eq!(
        document(&["hooks", "show", "secret_redactor", "--json"], "key")["key"],
        "secret_redactor"
    );
    document(&["--json", "skills"], "skills");
    let modes = document(&["--json", "mode"], "modes");
    assert!(modes["modes"].as_array().is_some_and(|rows| !rows.is_empty()), "{modes}");
    document(&["--json", "memory"], "topics");
    document(&["--json", "agent"], "agents");
    assert_eq!(
        document(&["--json", "project", "list"], "projects")["projects"],
        serde_json::json!([])
    );
    fixture.made_a_project(&fixture.project());
    let project = std::fs::canonicalize(fixture.project()).unwrap().display().to_string();
    let listed = document(&["--json", "project", "list"], "projects")["projects"].clone();
    assert_eq!(
        listed.as_array().map(|rows| rows.iter().map(|row| row["path"].clone()).collect::<Vec<_>>()),
        Some(vec![serde_json::json!(project)]),
        "a folder made a project with New project is the one project listed: {listed}"
    );

    document(&["--json", "models", "list"], "models");
    document(&["--json", "plugins"], "plugins");
    document(&["--json", "keys"], "keys");
    document(&["--json", "team"], "teams");
    document(&["--json", "task", "list"], "tasks");
    document(&["--json", "prompt"], "prompts");

    let refused = fixture.cli(&["skills", "install", "nowhere", "--json"]);
    assert!(
        !refused.ok && refused.all().contains("prints no JSON"),
        "a subcommand that prints no JSON took `--json` anyway: {}",
        refused.all()
    );
}

#[test]
fn the_operator_commands_that_read_json_print_the_rows_their_text_prints() {
    let parsed = |run: &common::Run, args: &str| -> serde_json::Value {
        serde_json::from_str(run.stdout.trim()).unwrap_or_else(|e| {
            panic!("`resolute {args}` printed something that is not JSON ({e}):\n{}", run.all())
        })
    };

    let fixture = Fixture::new("globals-json-operator");
    fixture.write_config(
        "[providers.planted]\napi_key = \"planted-credential-value\"\n\n\
         [mcp.servers.gone]\ncommand = \"/nonexistent/json-gate-server\"\n",
    );

    let shown = fixture.cli(&["--json", "config", "show"]);
    assert!(shown.ok, "{}", shown.all());
    let settings = parsed(&shown, "config show");
    let rows = settings["settings"].as_array().expect("settings is a list");
    let text = fixture.cli(&["config", "show"]);
    assert_eq!(
        rows.len(),
        text.stdout.lines().count(),
        "config show --json has a different number of settings from config show"
    );
    let credential = rows
        .iter()
        .find(|row| row["key"] == "providers.planted.api_key")
        .unwrap_or_else(|| panic!("the configured credential has no row: {settings}"));
    assert_eq!(credential["value"], "[REDACTED:providers.planted.api_key]");
    assert_eq!(credential["layer"], "user");
    assert!(
        !shown.stdout.contains("planted-credential-value"),
        "config show --json printed a credential:\n{}",
        shown.stdout
    );

    let status = fixture.cli(&["--json", "daemon", "status"]);
    assert!(status.ok, "{}", status.all());
    let status = parsed(&status, "daemon status");
    assert_eq!(status["state"], "stopped", "{status}");
    assert_eq!(status["pid"], serde_json::Value::Null, "{status}");

    for args in [&["--json", "mcp", "list"][..], &["mcp", "status", "gone", "--json"][..]] {
        let listed = fixture.cli(args);
        assert!(
            !listed.ok,
            "`resolute {}` succeeded with a server that cannot start",
            args.join(" ")
        );
        let listed = parsed(&listed, &args.join(" "));
        let servers = listed["servers"].as_array().expect("servers is a list");
        assert_eq!(servers.len(), 1, "{listed}");
        assert_eq!(servers[0]["name"], "gone");
        assert_eq!(servers[0]["connected"], false);
        assert_eq!(servers[0]["transport"], "stdio");
    }
    let unknown = fixture.cli(&["--json", "mcp", "status", "nowhere"]);
    assert!(!unknown.ok && unknown.stdout.trim().is_empty(), "{}", unknown.all());

    let watched = fixture.home().join("watched.log");
    std::fs::write(&watched, "line\n").unwrap();
    let args: serde_json::Map<String, serde_json::Value> = [
        ("action", serde_json::json!("create")),
        ("name", serde_json::json!("json-watch")),
        ("target_type", serde_json::json!("file")),
        ("target", serde_json::json!(watched.display().to_string())),
        ("interval_sec", serde_json::json!(60)),
        ("metrics", serde_json::json!(["size_bytes"])),
        ("completion_criteria", serde_json::json!(["file_stalled=99"])),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value))
    .collect();
    {
        let layout = resolute::storage::Layout::at(fixture.home());
        let policy = resolute::storage::perms::Policy::default();
        resolute::session::Meta {
            session_id: "s_json".to_string(),
            state: resolute::session::State::Running,
            project_path: fixture.home().display().to_string(),
            model_id: "test/model".to_string(),
            parent_session: None,
            last_seq: 0,
            log_version: resolute::session::SESSION_LOG_VERSION,
            min_reader: resolute::session::SESSION_LOG_VERSION,
        }
        .write(&layout, policy)
        .expect("the creating session's meta");
    }
    resolute::tools::canary::actions::run(
        &resolute::storage::Layout::at(fixture.home()),
        resolute::storage::perms::Policy::default(),
        "s_json",
        None,
        resolute::tools::canary::actions::By::Operator,
        &args,
    )
    .expect("the canary was not created");

    let canaries = fixture.cli(&["--json", "canary", "list"]);
    assert!(canaries.ok, "{}", canaries.all());
    let canaries = parsed(&canaries, "canary list");
    assert_eq!(canaries["canaries"][0]["name"], "json-watch", "{canaries}");
    assert_eq!(canaries["canaries"][0]["target"], watched.display().to_string());
    assert_eq!(canaries["canaries"][0]["status"], "active");

    let grants = fixture.cli(&["--json", "grants", "show"]);
    assert!(grants.ok, "{}", grants.all());
    let grants = parsed(&grants, "grants show");
    assert_eq!(grants["canaries"][0]["canary"], "json-watch", "{grants}");
    assert_eq!(grants["standing"], serde_json::json!([]), "{grants}");

    for (args, forms) in [
        (&["--json", "config", "get", "model.id"][..], "`config show`"),
        (&["--json", "daemon", "stop"][..], "`daemon status`"),
        (&["--json", "mcp", "add", "x"][..], "`mcp list` and `mcp status`"),
        (&["--json", "canary", "clean", "--orphaned"][..], "`canary list`"),
        (&["--json", "grants", "revoke", "4"][..], "`grants show` and `grants list`"),
    ] {
        let refused = fixture.cli(args);
        assert!(
            !refused.ok && refused.all().contains("prints no JSON") && refused.all().contains(forms),
            "`resolute {}` took `--json` without saying which forms read it: {}",
            args.join(" "),
            refused.all()
        );
    }
}

#[test]
fn grants_list_under_json_prints_the_session_grants_a_run_recorded() {
    let provider = common::FakeProvider::start(vec![common::Reply::text("Nothing to read.")]);
    let fixture = Fixture::new("globals-json-grants");
    std::fs::create_dir_all(fixture.project().join("src")).unwrap();
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test-model\"\nbase_url = \"{}\"\napi_key = \"fixture-key\"\n",
        provider.base_url()
    ));
    let run = fixture.cli(&["run", "--yes-fs-read", "src/**", "look"]);
    assert!(run.ok, "the session did not run: {}", run.all());
    let recorded: Vec<u64> = fixture
        .events()
        .iter()
        .filter(|e| e["type"] == "perm_grant" && e["payload"]["decision"] == "granted_session")
        .filter_map(|e| e["seq"].as_u64())
        .collect();
    assert!(!recorded.is_empty(), "--yes-fs-read recorded no session grant to list");

    let listed = fixture.cli(&["--json", "grants", "list"]);
    assert!(listed.ok, "{}", listed.all());
    let listed: serde_json::Value = serde_json::from_str(listed.stdout.trim())
        .unwrap_or_else(|e| panic!("grants list --json is not JSON ({e}):\n{}", listed.all()));
    let ids: Vec<u64> = listed["grants"]
        .as_array()
        .expect("grants is a list")
        .iter()
        .filter_map(|row| row["id"].as_u64())
        .collect();
    assert_eq!(ids, recorded, "{listed}");
    assert!(listed["session"].as_str().is_some_and(|id| id.starts_with("s_")), "{listed}");
}
