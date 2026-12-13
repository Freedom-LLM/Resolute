use super::{GLOBAL_FLAGS, GROUPS};

pub const COMMANDS: &str = "usage: resolute run [\"<task>\"] [flags]\n\
            resolute models list | add | show | remove | edit | default\n\
            resolute resume <id> [\"<task>\"] [--detach]\n\
            resolute sessions [--all] [--limit N] | sessions verify <id> | sessions accept <id>\n\
            resolute sessions clean [--state <s>] [--older-than <age>]\n\
            \x20                     [--cascade <id>] [--dry-run]\n\
            resolute attach [<id>] [--answers-on-stdin]\n\
            resolute kill <id> [--force] [--reason <text>]\n\
            resolute end <id> | resolute detach <id>\n\
            resolute session approve <id> <yes|no|session|always|folder> [reason] [--call <question_id>]\n\
            resolute session resume <id> --this-folder\n\
            resolute log <id> [--raw] [--tail N] [--from N] [--to N]\n\
            resolute undo <seq> [--cascade] [--force] [--session <id>]\n\
            resolute search <query> [--type <kind>] | resolute install <name>\n\
            resolute package <directory> [--check]\n\
            resolute list [--type <kind>] | resolute remove <name> [--type <kind>]\n\
            resolute agent uninstall <name> [--remove-folder] | resolute plugins remove <name>\n\
            resolute validate-schema <log_path>\n\
            resolute config show [--secrets] | defaults | check | get <key>\n\
            resolute config set <key> <value> | unset <key>\n\
            resolute keys add <name> <public-key-path> | keys list | keys remove <name>\n\
            resolute cache clear\n\
            resolute hooks list [--all] | show <key> | on <key> | off <key>\n\
            resolute prompt list [<category>] | show <id> | new <name> --category <c>\n\
            resolute prompt edit <id> | remove <id>\n\
            resolute export <file.tar.gz> [--with-secrets]\n\
            resolute import <file.tar.gz> [--into <dir>] [--force]\n\
            resolute daemon start | stop | restart | status\n\
            resolute setup [model|systemd|credentials|updates|dashboard|programs|platforms|doctor] [--answers-on-stdin] | setup systemd-refresh\n\
            resolute doctor [--json] [--fix] | doctor --landlock\n\
            resolute dashboard\n\
            resolute devices [list] | approve <code> | decline <code> | decline --all | revoke <id> | home [<id>] | lift\n\
            resolute devices keys add <name> --agent <agent> | keys list | keys revoke <name>\n\
            resolute automations [list] | show <id> | runs [<id>] [--limit N]\n\
            resolute automations enable <id> | disable <id> | remove <id>\n\
            resolute rebel show\n\
            resolute plugins status\n\
            resolute plugins new <name>\n\
            resolute plugins list | remove <name> | enable <name> | disable <name>\n\
            resolute plugins install <path|name> [--confined | --unconfined]\n\
            resolute backup now|list|status|enable|disable\n\
            resolute backup restore <snapshot> [--folder <folder>] [--into <dir>]\n\
            resolute backup forget <folder>\n\
            resolute update [--yes] | update check\n\
            resolute mcp server start | stop | status | clients\n\
            resolute mcp server token generate | rotate <id> | revoke <id> | list\n\
            resolute mcp list | resolute mcp reconnect <name> | resolute mcp serve\n\
            resolute mcp add <name> [--transport T] [--command C] [--args A,B] [--url U] [--socket-path P] [--trust L]\n\
            resolute mcp remove <name> | resolute mcp status [<name>] | resolute mcp auth <name>\n\
            resolute mcp relay list | enable <id> | disable <id> | status | test <id>\n\
            resolute canary list [--all] | canary seen <canary id> --through <time> | canary clean --orphaned [--yes | -y]\n\
            resolute usage [<session-id>] [--all] [--category session|mcp] [--json]\n\
            resolute audit --redaction\n\
            resolute help [<group>|<command>]\n\
            resolute manual [<words>]\n\
            resolute grants list [<session-id>] | show\n\
            resolute grants revoke <grant-id> --session <session-id>\n\
            resolute version [--verify] [--build-info]\n\
            resolute skills list | inspect <name> (or show <name>) | expand <name>\n\
            resolute skills new <name> | test <path> | search <term> | refresh\n\
            resolute skills pin <name>@<version> [--project] | unpin <name> [--project]\n\
            resolute skills install <path> [--allow-unverified] [--project] | skills remove <name>\n\
            resolute mode list\n\
            resolute memory list | show <topic> | summary | remove <topic> | clear\n\
            resolute agent list | search <query> | info <name> | status <name>\n\
            resolute agent install <path> [--allow-unverified] | activate <name>\n\
            resolute agent access show <name> | access grant|revoke <name> --projects <full path> | --can-message <agent> | --home-devices | --shared-memory\n\
            resolute agent messages <name> [--clear [--yes]] | memory clear <name> | budget <name>\n\
            resolute agent update <name> | pause <name> | resume <name> | terminate <name>\n\
            resolute agent wake <name> --from <producer> --about <text>\n\
            resolute agent assistant [<name>]\n\
            resolute team list | show <name> | tasks <name> | install <path> | uninstall <name>\n\
            resolute task list | show <id> | cancel <id>\n\
            resolute task assign <agent> <description> [--from <agent>]\n\
            resolute project list [--notes-read] | show [path] | close <path> | reopen <path> | remove <path> | remove --id <id> | accept <id> --folder <path> --identity <token> | move <old> <new>\n\
            resolute project delete <path> [--name <name>] | share <path> [--with-history] | reset-seq <path>\n\
            resolute scoreboard [show] [--all] [--stale] | scoreboard history <metric> [--limit n]";

pub struct Output {
    pub lines: Vec<String>,
    pub ok: bool,
}

pub fn run(args: &[&str]) -> Output {
    match args {
        [] => Output {
            lines: groups(),
            ok: true,
        },
        [topic] => match detail(topic) {
            Some(lines) => Output { lines, ok: true },
            None => Output {
                lines: vec![
                    format!("`{topic}` is not a command or a group."),
                    "Run `resolute help` for the groups.".to_string(),
                ],
                ok: false,
            },
        },
        _ => Output {
            lines: vec!["usage: resolute help [<group>|<command>]".to_string()],
            ok: false,
        },
    }
}

pub fn first_steps() -> String {
    format!(
        "Resolute {}\n\n\
         New here? `resolute setup` configures a model and how the daemon starts; then \
         `resolute run` opens a session.\n\
         `resolute --help` lists every command.",
        env!("CARGO_PKG_VERSION")
    )
}

fn groups() -> Vec<String> {
    let mut lines = vec![
        format!("Resolute {}", env!("CARGO_PKG_VERSION")),
        "New here? Start with `resolute setup`, then `resolute run`.".to_string(),
        String::new(),
        "Command groups - `resolute help <group>` for one of them:".to_string(),
        String::new(),
    ];
    let width = GROUPS.iter().map(|g| g.name.len()).max().unwrap_or(0);
    for group in GROUPS {
        let entries = if group.commands.is_empty() {
            group.in_session.join(", ")
        } else {
            group.commands.join(", ")
        };
        lines.push(format!(
            "  {:<width$}  {}",
            group.name,
            entries,
            width = width
        ));
    }
    lines.push(String::new());
    lines.push(
        "Every command and how to type it. `resolute help <command>` says more about one:".to_string(),
    );
    for line in COMMANDS.lines() {
        lines.push(format!(
            "  {}",
            line.trim_start_matches("usage: ").trim_end()
        ));
    }
    lines.push(String::new());
    lines.push("Flags, and the commands that read each one:".to_string());
    for flag in GLOBAL_FLAGS {
        lines.push(format!(
            "  {:<20}  {}",
            if flag.takes_value {
                format!("{} <value>", flag.flag)
            } else {
                flag.flag.to_string()
            },
            flag.description
        ));
        lines.push(format!("  {:<20}  read by {}", "", flag.read_by.which_commands()));
    }
    lines
}

fn detail(topic: &str) -> Option<Vec<String>> {
    if super::group_of(topic).is_none()
        && let Some(group) = GROUPS.iter().find(|g| g.name.eq_ignore_ascii_case(topic))
    {
        let mut lines = Vec::new();
        if group.commands.is_empty() {
            lines.push(format!("{} commands, in-session only", group.name));
        } else {
            lines.push(format!("{} commands", group.name));
            lines.push(String::new());
            for command in group.commands {
                lines.push(format!("  resolute {command}{}", subcommand_hint(command)));
            }
        }
        let mut own: Vec<String> = group.commands.iter().flat_map(|c| flags_of(c)).collect();
        own.extend(flags_of(&group.name.to_ascii_lowercase()));
        own.sort();
        own.dedup();
        if !own.is_empty() {
            lines.push(String::new());
            lines.push("Flags:".to_string());
            lines.extend(own);
        }
        if !group.in_session.is_empty() {
            lines.push(String::new());
            lines.push("Inside a session:".to_string());
            for command in group.in_session {
                lines.push(format!("  {command}"));
            }
        }
        return Some(lines);
    }

    let Some(group) = super::group_of(topic) else {
        return usage_lines(topic);
    };
    if topic.starts_with('/') {
        return Some(typed_in_a_session(topic, group));
    }
    let mut lines = vec![
        format!("resolute {topic}{}", subcommand_hint(topic)),
        String::new(),
        format!("Group: {}", group.name),
    ];
    let spelled = usage_clauses(topic);
    if !spelled.is_empty() {
        lines.push(String::new());
        lines.push("Usage:".to_string());
        lines.extend(spelled.into_iter().map(|clause| format!("  {clause}")));
    }
    let subs = super::subcommands(topic);
    if !subs.is_empty() {
        lines.push(String::new());
        lines.push("Subcommands:".to_string());
        for sub in subs {
            lines.push(format!("  resolute {topic} {sub}"));
        }
    }
    if !group.in_session.is_empty() {
        lines.push(String::new());
        lines.push(format!(
            "Inside a session, the {} group offers: {}",
            group.name,
            group.in_session.join(", ")
        ));
    }
    if topic == "run" {
        lines.push(String::new());
        lines.push("Flags:".to_string());
        for flag in super::run::FLAGS {
            let spelled = match flag.takes {
                Some(value) => format!("{} {value}", flag.spelling),
                None => flag.spelling.to_string(),
            };
            lines.push(format!("  {spelled:<24} {}", flag.does));
        }
        return Some(lines);
    }
    let own = flags_of(topic);
    if !own.is_empty() {
        lines.push(String::new());
        lines.push("Flags:".to_string());
        lines.extend(own);
    }
    lines.push(String::new());
    lines.push(json_line(topic));
    Some(lines)
}

fn typed_in_a_session(topic: &str, group: &super::Group) -> Vec<String> {
    let mut lines = vec![
        format!("{topic}, typed at the prompt inside a session"),
        String::new(),
    ];
    lines.extend(
        super::slash::HELP
            .lines()
            .map(str::trim)
            .filter(|row| row.split_whitespace().next() == Some(topic))
            .map(|row| format!("  {row}")),
    );
    lines.push(String::new());
    lines.push(format!("Group: {}", group.name));
    lines.push(String::new());
    lines.push(format!(
        "It is not typed after `resolute` on the command line: open a session with \
         `resolute run` or `resolute attach` and type `{topic}` there. `/help` in the \
         session lists every command it takes."
    ));
    lines
}

fn flags_of(topic: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for route in super::flags::ROUTES
        .iter()
        .chain(std::iter::once(&super::flags::SESSIONS_WITHOUT_A_SUBCOMMAND))
    {
        if route.words.first() != Some(&topic) {
            continue;
        }
        let under = route.words[1..].join(" ");
        for flag in route.switches {
            lines.push(spelled_flag(&under, flag, false));
        }
        for flag in route.values {
            lines.push(spelled_flag(&under, flag, true));
        }
    }
    lines.extend(flags_a_subcommand_takes(topic));
    lines.sort();
    lines.dedup();
    lines.extend(global_flags_read_by(topic));
    lines
}

fn flags_a_subcommand_takes(topic: &str) -> Vec<String> {
    if topic != "models" {
        return Vec::new();
    }
    let mut lines = Vec::new();
    for sub in ["add", "edit"] {
        for flag in super::models::accepted_flags(sub) {
            lines.push(spelled_flag(sub, &format!("--{flag}"), true));
        }
    }
    lines
}

fn global_flags_read_by(topic: &str) -> Vec<String> {
    super::GLOBAL_FLAGS
        .iter()
        .filter(|flag| flag.flag != "--json" && flag.read_by.reads(topic))
        .map(|flag| {
            let spelling = match flag.takes_value {
                true => format!("{} <value>", flag.flag),
                false => flag.flag.to_string(),
            };
            format!("  {spelling:<24} {}", flag.description)
        })
        .collect()
}

fn spelled_flag(under: &str, flag: &str, takes_a_value: bool) -> String {
    let spelling = if takes_a_value {
        format!("{flag} <value>")
    } else {
        flag.to_string()
    };
    if under.is_empty() {
        format!("  {spelling}")
    } else {
        format!("  {spelling:<24} with `{under}`")
    }
}

fn json_line(topic: &str) -> String {
    if !super::json_supported(topic) {
        return "  --json                 not read by this command - it refuses rather than \
                printing text"
            .to_string();
    }
    match super::json_output_shape(topic) {
        super::JsonShape::EventStream => {
            "  --json                 JSONL event stream on stdout, one event per line, no \
             interactive UI"
                .to_string()
        }
        super::JsonShape::Document => {
            "  --json                 one JSON document on stdout".to_string()
        }
    }
}

fn words_a_group_takes(group: &str) -> Vec<String> {
    let mut known: Vec<String> = crate::cli::subcommands(group).iter().map(|word| word.to_string()).collect();
    for line in usage_clauses(group) {
        let mut ours = false;
        for clause in line.split(" | ") {
            let clause = clause.trim();
            let named = clause.strip_prefix("resolute ").unwrap_or(clause);
            let mut parts = named.split_whitespace();
            let word = if clause.starts_with("resolute ") || named.starts_with(&format!("{group} ")) || named == group {
                ours = parts.next() == Some(group);
                if !ours {
                    continue;
                }
                parts.next()
            } else if ours {
                parts.next()
            } else {
                continue;
            };
            for held in word.unwrap_or_default().trim_matches(|c| c == '[' || c == ']').split('|') {
                known.push(held.to_string());
            }
        }
    }
    known
}

fn subcommand_distance(typed: &str, known: &str) -> usize {
    let mut row: Vec<usize> = (0..=known.chars().count()).collect();
    for (index, left) in typed.chars().enumerate() {
        let mut corner = row[0];
        row[0] = index + 1;
        for (offset, right) in known.chars().enumerate() {
            let above = row[offset + 1];
            row[offset + 1] = (above + 1).min(row[offset] + 1).min(corner + usize::from(left != right));
            corner = above;
        }
    }
    *row.last().unwrap()
}

pub fn not_a_command(group: &str, args: &[&str]) -> Option<String> {
    let typed = *args.first()?;
    let known = words_a_group_takes(group);
    if typed.is_empty() || typed.starts_with('-') || known.iter().any(|word| word == typed) {
        return None;
    }
    let typed_len = typed.chars().count();
    let nearest = known.iter()
        .filter(|word| !word.is_empty() && !word.starts_with('-') && word.chars().all(|ch| ch.is_ascii_lowercase() || ch == '-'))
        .filter(|word| typed_len.abs_diff(word.len()) <= 2)
        .map(|word| (subcommand_distance(typed, word), word))
        .filter(|(distance, word)| *distance <= if typed_len.min(word.len()) <= 3 { 1 } else { 2 })
        .min();
    let suggestion = match nearest {
        Some((_, word)) => format!("Did you mean `resolute {group} {word}`? "),
        None if crate::cli::known_command(&format!("{group}s")) => format!("Did you mean `resolute {group}s`? "),
        None => String::new(),
    };
    Some(crate::cli::Message::error(
        "resolute",
        &format!("`{group} {typed}` is not a command"),
        &format!("{suggestion}`resolute help {group}` says what `{group}` takes."),
    ))
}

pub fn usage_clauses(topic: &str) -> Vec<String> {
    COMMANDS
        .lines()
        .map(|line| line.trim_start_matches("usage: ").trim())
        .filter(|line| {
            line.split(" | ")
                .filter_map(|clause| clause.trim().strip_prefix("resolute "))
                .any(|rest| rest.split_whitespace().next() == Some(topic))
        })
        .map(str::to_string)
        .collect()
}


fn usage_lines(topic: &str) -> Option<Vec<String>> {
    let hits = usage_clauses(topic);
    if hits.is_empty() {
        return None;
    }
    let mut lines = vec![format!("resolute {topic}"), String::new()];
    lines.extend(hits.into_iter().map(|line| format!("  {line}")));
    let own = flags_of(topic);
    if !own.is_empty() {
        lines.push(String::new());
        lines.push("Flags:".to_string());
        lines.extend(own);
    }
    lines.push(String::new());
    lines.push(json_line(topic));
    lines.push(String::new());
    lines.push(format!(
        "This command is in none of the {} command groups; `resolute help` lists it with every other command.",
        GROUPS.len()
    ));
    Some(lines)
}

fn subcommand_hint(verb: &str) -> String {
    let subs = super::subcommands(verb);
    if subs.is_empty() {
        String::new()
    } else {
        format!(" {}", subs.join("|"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_help_is_exhaustive_and_not_just_the_thirteen_groups() {
        let text = run(&[]).lines.join("\n");
        assert!(
            !text.to_lowercase().contains("telemetry"),
            "`resolute help` offers a command that does not exist:\n{text}"
        );
        for command in ["audit", "grants", "package", "doctor", "usage"] {
            assert!(
                text.contains(&format!("resolute {command}")),
                "`resolute help` never mentions `{command}`:\n{text}"
            );
        }
    }

    #[test]
    fn bare_help_lists_every_group_and_the_global_flags() {
        let out = run(&[]);
        assert!(out.ok);
        let text = out.lines.join("\n");
        for group in GROUPS {
            assert!(text.contains(group.name), "group `{}` missing", group.name);
        }
        for flag in GLOBAL_FLAGS {
            assert!(text.contains(flag.flag), "flag `{}` missing", flag.flag);
        }
    }

    #[test]
    fn a_group_lists_its_commands_and_its_slash_commands() {
        let out = run(&["Model"]);
        assert!(out.ok);
        let text = out.lines.join("\n");
        assert!(text.contains("resolute models"), "{text}");
        assert!(text.contains("/model"), "{text}");
    }

    #[test]
    fn a_command_shows_its_group_and_its_subcommands() {
        let out = run(&["models"]);
        assert!(out.ok);
        let text = out.lines.join("\n");
        assert!(text.contains("Group: Model"), "{text}");
        assert!(text.contains("resolute models list"), "{text}");
    }

    #[test]
    fn an_unknown_topic_fails_and_points_at_the_index() {
        let out = run(&["nonsense"]);
        assert!(!out.ok);
        let text = out.lines.join("\n");
        assert!(text.contains("nonsense"), "{text}");
        assert!(text.contains("resolute help"), "{text}");
    }

    #[test]
    fn every_group_is_reachable_by_its_own_name() {
        for group in GROUPS {
            assert!(run(&[group.name]).ok, "`help {}` failed", group.name);
        }
    }

    #[test]
    fn every_command_the_groups_name_is_reachable() {
        for group in GROUPS {
            for command in group.commands {
                assert!(run(&[command]).ok, "`help {command}` failed");
            }
        }
    }

    #[test]
    fn no_group_page_has_a_heading_with_nothing_under_it() {
        for group in GROUPS {
            let page = detail(group.name).expect("every group has a page");
            let body: Vec<&String> = page.iter().skip(1).collect();
            assert!(
                body.iter().any(|line| !line.trim().is_empty()),
                "`help {}` is a heading and nothing else: {page:?}",
                group.name
            );
            if group.commands.is_empty() {
                assert!(
                    page[0].contains("in-session"),
                    "`help {}` promises shell commands it does not have: {:?}",
                    group.name,
                    page[0]
                );
            }
        }
    }

    #[test]
    fn the_group_count_in_copy_is_the_group_count() {
        let page = detail("audit").expect("an ungrouped verb still has a page");
        let line = page
            .iter()
            .find(|line| line.contains("command groups"))
            .expect("the page names the group count");
        assert!(
            line.contains(&GROUPS.len().to_string()),
            "the page states a group count that is not the {} `GROUPS` holds: {line:?}",
            GROUPS.len()
        );
    }

    #[test]
    fn a_command_page_says_whose_in_session_commands_it_is_listing() {
        for group in GROUPS {
            for command in group.commands {
                if GROUPS.iter().any(|g| g.name.eq_ignore_ascii_case(command)) {
                    continue;
                }
                let page = detail(command).unwrap_or_else(|| panic!("`{command}` has no page"));
                if let Some(line) = page
                    .iter()
                    .find(|line| line.starts_with("Inside a session"))
                {
                    assert!(
                        line.contains(group.name),
                        "`help {command}` lists in-session commands without saying \
                         they are the {} group's: {line:?}",
                        group.name
                    );
                }
            }
        }
    }

    #[test]
    fn a_command_typed_in_a_session_is_described_and_not_offered_as_a_command_line() {
        let typed: Vec<&str> = GROUPS.iter().flat_map(|group| group.in_session.iter().copied()).collect();
        assert!(typed.contains(&"/context"), "no in-session command was found to ask about: {typed:?}");
        for topic in typed {
            let out = run(&[topic]);
            assert!(out.ok, "`help {topic}` failed");
            let page = out.lines.join("\n");
            assert!(
                !page.contains(&format!("resolute {topic}")),
                "`help {topic}` offers `resolute {topic}`, which the command line refuses:\n{page}"
            );
            assert!(
                !page.contains("--json") && !page.contains("--project"),
                "`help {topic}` lists command-line flags an in-session command does not take:\n{page}"
            );
            let described = out.lines.iter().find(|line| line.split_whitespace().next() == Some(topic));
            let words = described.map(|line| line.trim_start()[topic.len()..].trim().to_string()).unwrap_or_default();
            assert!(
                !words.is_empty(),
                "`help {topic}` never says what {topic} does, though `/help` in a session does:\n{page}"
            );
        }
    }

    #[test]
    fn every_subcommand_a_command_takes_is_in_its_usage() {
        let mut checked = 0;
        let mut untyped = Vec::new();
        for group in GROUPS {
            for command in group.commands {
                let usage = usage_clauses(command).join(" ");
                for sub in super::super::subcommands(command) {
                    checked += 1;
                    if !usage.split(|c: char| !c.is_ascii_alphanumeric() && c != '-').any(|word| word == *sub) {
                        untyped.push(format!("{command} {sub}"));
                    }
                }
            }
        }
        assert!(checked > 20, "only {checked} subcommands were found to check");
        assert!(
            untyped.is_empty(),
            "`resolute help` lists these as subcommands and no usage line shows how to type them: {untyped:?}"
        );
    }

    #[test]
    fn no_group_renders_with_an_empty_command_column() {
        let rendered = groups();
        for group in GROUPS {
            let row = rendered
                .iter()
                .find(|line| line.trim_start().starts_with(group.name))
                .unwrap_or_else(|| panic!("`{}` has no row at all", group.name));
            let after = row.trim_start()[group.name.len()..].trim();
            assert!(
                !after.is_empty(),
                "the `{}` row is a name and a blank: {row:?}",
                group.name
            );
        }
    }
}
