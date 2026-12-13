const MANUAL: &str = include_str!("../docs/manual.md");

fn block_after(marker: &str) -> String {
    let at = MANUAL
        .find(marker)
        .unwrap_or_else(|| panic!("the manual no longer says `{marker}`"));
    let open = MANUAL[at..]
        .find("```toml\n")
        .unwrap_or_else(|| panic!("no toml block follows `{marker}`"))
        + at
        + "```toml\n".len();
    let close = MANUAL[open..]
        .find("\n```")
        .unwrap_or_else(|| panic!("an unclosed toml block follows `{marker}`"))
        + open;
    MANUAL[open..close].to_string()
}

#[test]
fn the_contribution_manifest_the_manual_prints_is_one_that_loads() {
    let body = block_after("described the same way: one file, `resolute.toml`");
    assert!(
        body.contains("[contribution]") && body.contains("[skill]"),
        "the block found is not the contribution example:\n{body}"
    );

    let header = resolute::contribution::Header::parse("pdf-extract", &body)
        .expect("the manual's own example does not parse as a contribution header");
    assert_eq!(header.kind, resolute::contribution::Kind::Skill);

    let skill = resolute::skills::manifest::load("pdf-extract", &body).unwrap_or_else(|err| {
        panic!("an operator copying the manual's example gets a skill that will not load: {err}")
    });
    assert_eq!(
        skill.name, header.name,
        "the example's two names disagree, which the installer refuses"
    );

    resolute::skills::install::validate(resolute::contribution::Kind::Skill, "pdf-extract", &body)
        .expect("the manual's example is refused by the installer it tells you to use");
}

#[test]
fn the_grant_scopes_the_manual_prints_are_ones_the_product_derives() {
    let write = resolute::tools::class_token(Some(resolute::tools::ToolClass::Write));
    let execute = resolute::tools::grant_class("Notebook", Some("execute"), None);
    assert_ne!(
        write, execute,
        "the two classes this checks are the same one"
    );

    for (marker, tool, class) in [
        ("**Every other class prompts**", "Write", write.as_str()),
        (
            "**A call that runs code carries its own scope",
            "Notebook",
            execute.as_str(),
        ),
    ] {
        let body = block_after(marker);
        let scope = body
            .lines()
            .find_map(|line| line.trim().strip_prefix("scope = "))
            .unwrap_or_else(|| panic!("no scope in the block after `{marker}`:\n{body}"))
            .trim_matches('"');
        let parsed = resolute::sandbox::grants::Scope::parse(scope)
            .unwrap_or_else(|| panic!("the manual prints `{scope}`, which does not parse"));
        assert_eq!(
            parsed.class, class,
            "the manual's example grant for {tool} names a class the product does not use"
        );
        assert!(
            body.contains(&format!("tool = \"{tool}\"")),
            "the block after `{marker}` is not the one for {tool}:\n{body}"
        );
        let granted =
            resolute::sandbox::grants::Grant::session(tool, parsed, 1, "the manual's example");
        assert!(
            granted.covers(tool, class, "src/main.rs"),
            "a grant written exactly as the manual prints it covers nothing"
        );
    }
}

#[test]
fn the_hook_positions_the_manual_counts_are_the_ones_the_binary_has() {
    let declared = resolute::hooks::positions();
    let dormant = resolute::hooks::dormant_positions();

    let words = [
        (0, "no"),
        (1, "one"),
        (2, "two"),
        (3, "three"),
        (4, "four"),
        (5, "five"),
        (6, "six"),
    ];
    let word = |n: usize| {
        words
            .iter()
            .find(|(k, _)| *k == n)
            .map(|(_, w)| *w)
            .unwrap_or_else(|| panic!("no word for {n}"))
    };

    let claim = format!(
        "**The {} that do not fire, and why.** Twenty-seven hook positions are declared.",
        word(dormant.len())
    );
    assert!(
        MANUAL.contains(&claim),
        "the manual does not say `{claim}`, and there are {} declared positions",
        declared.len()
    );
    assert_eq!(
        declared.len(),
        27,
        "the count of declared positions moved and the manual still spells out twenty-seven"
    );

    let table = &MANUAL[MANUAL.find(&claim).expect("the claim")..];
    let table = &table[..table
        .find("\n\n`on_usage_milestone`")
        .expect("the table ends")];
    for event in &dormant {
        assert!(
            table.contains(&format!("| `{event}` |")),
            "`{event}` does not fire and the manual's table does not list it"
        );
    }
    assert_eq!(
        table.matches("\n| `").count(),
        dormant.len(),
        "the table lists a position that fires, or misses one that does not:\n{table}"
    );
}

#[test]
fn every_flag_and_verb_the_manual_prints_is_one_the_command_declares() {
    for (synopsis, usage, what) in [
        (
            "resolute prompt list | show | new | edit | remove",
            resolute::cli::prompt_cmd::USAGE,
            "the prompt library",
        ),
        (
            "resolute import <file.tar.gz> [--into <dir>] [--force]",
            resolute::cli::backup_cmd::IMPORT_USAGE,
            "import",
        ),
        (
            "resolute grants list [<session-id>]",
            resolute::cli::grants_cmd::USAGE,
            "grants",
        ),
    ] {
        assert!(
            MANUAL.contains(synopsis),
            "the manual no longer prints `{synopsis}`"
        );
        let tokens: Vec<&str> = synopsis
            .split_whitespace()
            .map(|t| t.trim_matches(|c| c == '[' || c == ']' || c == '|'))
            .filter(|t| t.starts_with("--") || t.chars().all(|c| c.is_ascii_lowercase()))
            .filter(|t| !t.is_empty() && *t != "resolute")
            .collect();
        assert!(
            tokens.len() > 1,
            "`{synopsis}` gives nothing to check, so this proves nothing about {what}"
        );
        for token in tokens {
            assert!(
                usage.contains(token),
                "the manual offers `{token}` for {what} and the command's own usage does \
                 not name it:\n{usage}"
            );
        }
    }

    for (verb, usage) in [
        ("delete", resolute::cli::prompt_cmd::USAGE),
        ("--merge", resolute::cli::backup_cmd::IMPORT_USAGE),
    ] {
        assert!(
            !usage.contains(verb),
            "`{verb}` is something the command takes and the manual never prints it"
        );
    }

    for line in [
        "resolute sessions clean",
        "resolute config show --secrets",
        "resolute grants revoke <grant-id> --session <session-id>",
    ] {
        assert!(
            MANUAL.contains(line),
            "the manual no longer prints `{line}`"
        );
        let head = line
            .strip_prefix("resolute ")
            .and_then(|rest| rest.split_whitespace().next())
            .expect("a command name");
        assert!(
            resolute::cli::help_cmd::COMMANDS.lines().any(|l| l
                .contains(&format!("resolute {head} "))
                && line
                    .split_whitespace()
                    .skip(2)
                    .filter(|t| !t.starts_with('<') && !t.starts_with('['))
                    .all(|t| l.contains(t))),
            "the manual prints `{line}` and no line of the binary's own list of every \
             command carries it"
        );
    }
}

#[test]
fn the_hook_the_manual_prints_is_one_that_loads_and_fires() {
    let body = block_after("`on_usage_milestone` fires, and you say when");
    assert!(
        body.contains("on_usage_milestone"),
        "the block found is not the milestone example:\n{body}"
    );

    let dir = resolute::storage::scratch::root()
        .join(format!("resolute-manual-hook-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let held = dir.join("operator-config");
    std::fs::create_dir_all(&held).expect("an operator configuration directory");
    std::fs::write(held.join("config.toml"), &body).expect("the config");
    let nowhere = dir.join("nothing-here");
    let config = resolute::config::load(&resolute::config::load::Paths {
        system_dir: nowhere.clone(),
        user_dir: held,
        project_dir: nowhere,
    })
    .expect("the manual's block parses");
    let configured = resolute::hooks::runner::configured(&config);
    assert_eq!(
        configured.len(),
        1,
        "an operator copying the manual's hook gets {} hooks, and no fault says why: {:?}",
        configured.len(),
        resolute::hooks::runner::hook_faults(&config)
    );
    assert_eq!(configured[0].event, "on_usage_milestone");
    assert_eq!(configured[0].milestones, vec![50, 80]);
    assert!(
        !configured[0].command.is_empty(),
        "the example declares no command, so nothing would run"
    );
    assert!(
        resolute::hooks::position_fires(&configured[0].event),
        "the manual's example hangs on a position that does not fire"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

const INSTALL: &str = include_str!("../docs/install.md");

#[test]
fn the_installation_guide_accounts_for_every_tool_that_has_a_body() {
    let flat = INSTALL
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join(" ");
    let needs_nothing = flat
        .split_once("So do most tools: ")
        .expect("the list of tools that need nothing")
        .1;
    let needs_nothing = &needs_nothing[..needs_nothing.find('.').expect("the list ends")];
    let listed: Vec<&str> = needs_nothing
        .split([',', '\n'])
        .flat_map(|part| part.split(" and "))
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .collect();

    let table = INSTALL
        .split_once("do more when a dependency is present")
        .expect("the dependency table")
        .1;
    let table = &table[..table
        .find("\n\n")
        .and_then(|blank| table[blank + 2..].find("\n\n").map(|next| blank + 2 + next))
        .expect("the table is followed by prose")];

    for dependency in resolute::install::optional::DEPENDENCIES {
        assert!(
            table.lines().any(|line| {
                line.split('|')
                    .nth(2)
                    .is_some_and(|cell| cell.trim() == dependency.tool)
            }),
            "`{}` declares an optional dependency and the guide's table does not name it",
            dependency.tool
        );
        assert!(
            !listed.contains(&dependency.tool),
            "`{}` declares an optional dependency and the guide lists it as needing nothing",
            dependency.tool
        );
    }

    for tool in resolute::tools::exec::IMPLEMENTED {
        let in_list = listed.contains(tool);
        let in_table = table.lines().any(|line| {
            line.split('|')
                .nth(2)
                .is_some_and(|cell| cell.trim() == *tool)
        });
        assert!(
            in_list || in_table,
            "`{tool}` has a body and the installation guide accounts for it nowhere"
        );
        assert!(
            !(in_list && in_table),
            "`{tool}` is listed as needing nothing and as having a dependency"
        );
    }
    for tool in &listed {
        assert!(
            resolute::tools::exec::is_implemented(tool),
            "the guide lists `{tool}` as a tool that needs nothing and it has no body"
        );
    }
    assert_eq!(
        listed.len() + table.lines().filter(|l| l.starts_with("| `")).count(),
        resolute::tools::exec::IMPLEMENTED.len(),
        "the guide's two lists do not add up to the tools that have a body"
    );
}

const QUICKSTART: &str = include_str!("../docs/quickstart.md");

#[test]
fn the_quickstart_counts_the_commands_it_carries() {
    let words = [
        (4, "Four"),
        (5, "Five"),
        (6, "Six"),
        (7, "Seven"),
        (8, "Eight"),
        (9, "Nine"),
        (10, "Ten"),
    ];
    let total = QUICKSTART
        .lines()
        .filter(|line| line.starts_with("$ "))
        .count();
    let word = words
        .iter()
        .find(|(n, _)| *n == total)
        .map(|(_, w)| *w)
        .unwrap_or_else(|| panic!("no word for {total} commands"));
    assert!(
        QUICKSTART.contains(&format!("{word} commands")),
        "the quickstart carries {total} commands and does not say `{word} commands`"
    );

    let run: Vec<&str> = QUICKSTART
        .lines()
        .filter_map(|line| line.strip_prefix("$ "))
        .filter(|c| c.starts_with("resolute "))
        .collect();
    let mut not_run: Vec<&str> = Vec::new();
    let mut block: Vec<&str> = Vec::new();
    let mut last_block: Vec<&str> = Vec::new();
    let mut inside = false;
    for line in QUICKSTART.lines() {
        if line.starts_with("```") {
            if inside {
                last_block = std::mem::take(&mut block);
            }
            inside = !inside;
            continue;
        }
        if inside {
            if let Some(command) = line.strip_prefix("$ ") {
                block.push(command);
            }
        } else if last_block.iter().any(|command| command.starts_with("cargo build")) {
            not_run.append(&mut last_block);
        }
    }
    assert!(
        !run.is_empty() && !not_run.is_empty(),
        "one of the two kinds is empty, so the claim about which run proves nothing"
    );
    let not_run_word = words
        .iter()
        .find(|(n, _)| *n == not_run.len())
        .map(|(_, w)| w.to_lowercase())
        .unwrap_or_else(|| panic!("no word for {} commands", not_run.len()));
    assert!(
        QUICKSTART.contains(&format!(
            "The\n> {not_run_word} build commands are not run"
        )),
        "{} commands are not run and the quickstart does not say `{not_run_word}`",
        not_run.len()
    );
    assert!(
        QUICKSTART.contains("**Every `resolute` command in a fenced block in this file is executed"),
        "the quickstart claims more than the suite runs: it runs the {} commands \
         beginning `resolute ` and not the other {}",
        run.len(),
        not_run.len()
    );

    let readme = include_str!("../../../README.md");
    assert!(
        readme.contains("Every `resolute` command in its command blocks is executed"),
        "the root readme claims the suite runs every command in the quickstart"
    );
    assert!(
        readme.contains(&format!("{} commands", word.to_lowercase())),
        "the root readme and the quickstart give different counts"
    );
}

#[test]
fn every_document_gives_the_same_account_of_tool_egress() {
    let security = include_str!("../../../SECURITY.md");
    let readme = include_str!("../../../README.md");

    let flat = |text: &str| {
        text.lines()
            .map(str::trim_end)
            .collect::<Vec<_>>()
            .join(" ")
    };
    let (security, readme, manual) = (flat(security), flat(readme), flat(MANUAL));

    for (name, text) in [
        ("SECURITY.md", &security),
        ("README.md", &readme),
        ("docs/manual.md", &manual),
    ] {
        assert!(
            text.contains("Ubuntu 24.04"),
            "{name} describes tool egress without naming the case where the kernel \
             refuses a namespace"
        );
        assert!(
            text.contains("`Network egress` row") || text.contains("Network egress` row"),
            "{name} does not send the reader to the row that says which case they are in"
        );
        assert!(
            !text.contains("is **not** applied to tool subprocesses"),
            "{name} says the namespace is never applied to a tool, and it is applied \
             wherever the kernel allows one"
        );
    }

    assert!(
        security.contains("in three cases"),
        "the security policy no longer counts the cases it describes"
    );
    for case in [
        "unprivileged network namespace is allowed",
        "kernel refuses a namespace",
        "`sandbox = false`",
    ] {
        assert!(
            security.contains(case),
            "the security policy leaves out the case `{case}`"
        );
    }
}

const NOT_A_GIT_VERB: &[(&str, &str, &str)] = &[(
    "deps-update",
    "push",
    "`a chore to push through` is the English idiom, not the git operation",
)];

#[test]
fn a_shipped_skill_that_asks_for_a_refused_git_command_says_where_it_goes() {
    let nine = resolute::tools::inspect::GIT_COMMANDS;
    assert_eq!(
        nine.len(),
        9,
        "the tool takes {} commands and four shipped surfaces call it nine",
        nine.len()
    );

    let mut excused = vec![false; NOT_A_GIT_VERB.len()];
    let mut carrying = Vec::new();

    assert!(
        !resolute::skills::builtin::BUILTINS.is_empty(),
        "no skill ships with this build, so this walk checks nothing"
    );
    for skill in resolute::skills::builtin::BUILTINS {
        let flat = skill
            .instructions
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let says =
            flat.contains("nine commands the Git tool") || flat.contains("Git tool takes nine");

        let mut asks_for: Vec<&str> = Vec::new();
        for verb in ["push", "pushing", "rebase", "cherry-pick", "tag", "tagging"] {
            if !flat
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
                .any(|word| word.eq_ignore_ascii_case(verb))
            {
                continue;
            }
            let root = verb.trim_end_matches("ing").trim_end_matches("ping");
            match NOT_A_GIT_VERB
                .iter()
                .position(|(s, w, _)| *s == skill.name && w.starts_with(root))
            {
                Some(at) => excused[at] = true,
                None => asks_for.push(verb),
            }
        }

        if says {
            carrying.push(skill.name);
            for command in nine {
                assert!(
                    flat.contains(&format!("`{command}`")),
                    "`{}` says the Git tool takes nine commands and does not name `{command}`",
                    skill.name
                );
            }
            for named in flat
                .split('`')
                .skip(1)
                .step_by(2)
                .filter(|word| word.chars().all(|c| c.is_ascii_lowercase()))
                .filter(|word| {
                    ["status", "log", "diff", "branch"].contains(word) || nine.contains(word)
                })
            {
                assert!(
                    nine.contains(&named),
                    "`{}` lists `{named}` among the commands the Git tool takes and it does not",
                    skill.name
                );
            }
            assert!(
                flat.contains("goes through the permission pipeline"),
                "`{}` says which commands the tool takes and not what happens to the rest",
                skill.name
            );
            continue;
        }

        assert!(
            asks_for.is_empty(),
            "`{}` asks for {asks_for:?}, which the Git tool refuses, and does not say \
             where that work goes",
            skill.name
        );
    }

    assert!(
        carrying.len() >= 3,
        "only {} shipped skills carry the note, so this proves little: {carrying:?}",
        carrying.len()
    );
    for (at, (skill, word, why)) in NOT_A_GIT_VERB.iter().enumerate() {
        assert!(
            excused[at],
            "`{skill}` no longer says `{word}`, so this exemption has outlived what it \
             excused ({why}). Delete the row."
        );
    }
}

#[test]
fn the_manual_prints_each_shipped_skills_own_summary() {
    let table = MANUAL
        .split_once("`resolute skills list` shows them as `built-in` on a fresh")
        .expect("the built-in skill table")
        .1;
    let table = &table[table.find("|---|---|").expect("the table header")..];
    let table = &table[..table.find("\n\n").expect("the table ends")];

    assert!(
        !resolute::skills::builtin::BUILTINS.is_empty(),
        "no skill ships with this build, so this walk checks nothing"
    );
    for skill in resolute::skills::builtin::BUILTINS {
        let summary = skill
            .manifest
            .lines()
            .find_map(|line| line.trim().strip_prefix("summary = "))
            .unwrap_or_else(|| panic!("`{}` declares no summary", skill.name))
            .trim_matches('"');
        assert!(
            table.contains(&format!("| `{}` | {summary} |", skill.name)),
            "the manual's row for `{}` is not its own summary, `{summary}`",
            skill.name
        );
    }
}

#[test]
fn no_shipped_skill_names_a_host_the_project_does_not_have() {
    assert!(
        !resolute::skills::builtin::BUILTINS.is_empty(),
        "no skill ships with this build, so this walk checks nothing"
    );
    for skill in resolute::skills::builtin::BUILTINS {
        for (what, text) in [("manifest", skill.manifest), ("body", skill.instructions)] {
            let lowered = text.to_lowercase();
            for host in ["github", "gitlab", "bitbucket", "codeberg", "gitea"] {
                assert!(
                    !lowered.contains(host),
                    "`{}`'s {what} names `{host}`, which this project has no presence on",
                    skill.name
                );
            }
        }
    }
}
