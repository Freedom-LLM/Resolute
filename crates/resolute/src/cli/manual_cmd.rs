const MANUAL: &str = include_str!("../../docs/manual.md");

const MOST_SECTIONS_SHOWN: usize = 3;

const MOST_LINES_SHOWN: usize = 256;

const MOST_HEADINGS_NAMED: usize = 12;

pub struct Output {
    pub lines: Vec<String>,
    pub ok: bool,
}

struct Section<'a> {
    heading: &'a str,
    level: usize,
    body: Vec<&'a str>,
}

fn sections() -> Vec<Section<'static>> {
    let mut out: Vec<Section<'static>> = Vec::new();
    let mut fenced = false;
    for line in MANUAL.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        let level = line.chars().take_while(|c| *c == '#').count();
        if !fenced && (1..=4).contains(&level) && line[level..].starts_with(' ') {
            out.push(Section { heading: line[level..].trim(), level, body: Vec::new() });
        } else if let Some(section) = out.last_mut() {
            section.body.push(line);
        }
    }
    out
}

fn mentions_every_word(section: &Section<'_>, words: &[String]) -> (bool, usize) {
    let heading = section.heading.to_lowercase();
    let body = section.body.join("\n").to_lowercase();
    let all = words.iter().all(|word| heading.contains(word.as_str()) || body.contains(word.as_str()));
    let in_heading = words.iter().filter(|word| heading.contains(word.as_str())).count();
    (all, in_heading)
}

fn manual_query_word(word: &str) -> String {
    let word = word.trim_matches(|character: char| !character.is_alphanumeric()).to_lowercase();
    match word.as_str() {
        "what's" | "what\u{2019}s" => "whats".to_string(),
        _ => word,
    }
}

fn construction_heading(args: &[&str]) -> Option<&'static str> {
    let mut omitted = false;
    let words: Vec<String> = args.iter().flat_map(|arg| arg.split_whitespace()).filter_map(|word| {
        let word = manual_query_word(word);
        if matches!(word.as_str(), "how" | "to" | "do" | "i" | "a" | "an" | "the" | "my" | "custom" | "own" | "me" | "can" | "you") {
            omitted = true;
            return None;
        }
        Some(match word.as_str() {
            "packaging" | "packaged" | "packages" => "package",
            "plugins" => "plugin",
            "skills" => "skill",
            "building" | "built" | "builds" => "build",
            "make" | "making" | "made" | "makes" => "mak",
            "create" | "creating" | "created" | "creates" => "creat",
            "write" | "writing" | "written" | "wrote" | "writes" => "writ",
            "developing" | "developed" | "develops" => "develop",
            "authoring" | "authored" | "authors" => "author",
            "adding" | "added" | "adds" => "add",
            "scaffolding" | "scaffolded" | "scaffolds" => "scaffold",
            _ => word.as_str(),
        }.to_string())
    }).collect();
    if words.len() == 3 && words[1] == "mcp" && words[2] == "server"
        && matches!(words[0].as_str(), "build" | "mak" | "creat" | "writ" | "develop" | "author" | "add" | "new" | "scaffold" | "package")
    {
        return Some("MCP");
    }
    let plugin = words.iter().any(|word| word == "plugin");
    let skill = words.iter().any(|word| word == "skill");
    let construction = words.iter().enumerate().any(|(at, word)| {
        if !matches!(word.as_str(), "build" | "mak" | "creat" | "writ" | "develop" | "author" | "add" | "new" | "scaffold" | "package") {
            return false;
        }
        let rest = &words[at + 1..];
        let topic_at = if rest.first().is_some_and(|word| word == "mcp") {
            let plugin_at = if rest.get(1).is_some_and(|word| word == "server") { 2 } else { 1 };
            if rest.get(plugin_at).is_none_or(|word| word != "plugin") { return false; }
            plugin_at
        } else { 0 };
        if rest.get(topic_at).is_none_or(|word| !matches!(word.as_str(), "plugin" | "skill")) { return false; }
        rest.get(topic_at + 1).is_none_or(|word| {
            matches!(word.as_str(), "that" | "which" | "with" | "for" | "in" | "not" | "missing" | "fails" | "failed" | "doesn't" | "isn't")
                || (matches!(word.as_str(), "is" | "are") && rest.get(topic_at + 2).is_some_and(|word| matches!(word.as_str(), "not" | "missing" | "absent" | "unavailable")))
        })
    });
    if plugin == skill || !(construction || (omitted && words.len() == 1)) {
        return None;
    }
    Some(if plugin { "Plugin quickstart: build a plugin" } else { "Skill quickstart: build a skill" })
}

const NEGATIONS_BEFORE_WORK: &[&str] = &["not", "doesn't", "doesnt", "don't", "dont", "isn't", "isnt", "won't", "wont", "cannot", "can't", "cant"];

const WORDS_THAT_SAY_SOMETHING_FAILS: &[&str] = &["broken", "broke", "fails", "failing", "failed", "fail"];

const WORDS_A_TROUBLE_REPORT_ADDS: &[&str] = &["how", "to", "do", "does", "i", "a", "an", "the", "my", "is", "it", "its", "new", "why", "what", "whats", "me", "can", "you", "own", "work", "works", "working"];

fn what_a_trouble_report_is_about(args: &[&str]) -> Option<Vec<String>> {
    let words: Vec<String> = args.iter().flat_map(|arg| arg.split_whitespace()).map(manual_query_word).collect();
    let negated_work = words.windows(2).any(|pair| NEGATIONS_BEFORE_WORK.contains(&pair[0].as_str()) && matches!(pair[1].as_str(), "work" | "works" | "working"));
    if !negated_work && !words.iter().any(|word| WORDS_THAT_SAY_SOMETHING_FAILS.contains(&word.as_str())) {
        return None;
    }
    Some(words.into_iter().filter(|word| {
        !word.is_empty() && !NEGATIONS_BEFORE_WORK.contains(&word.as_str()) && !WORDS_THAT_SAY_SOMETHING_FAILS.contains(&word.as_str()) && !WORDS_A_TROUBLE_REPORT_ADDS.contains(&word.as_str())
    }).collect())
}

fn how_well_a_trouble_section_names(section: &Section<'_>, subject: &[String]) -> usize {
    let heading: Vec<String> = section.heading.split_whitespace().map(manual_query_word).collect();
    if heading.first().map(String::as_str) != Some("when") || !heading.iter().any(|word| matches!(word.as_str(), "cannot" | "fails" | "stops")) {
        return 0;
    }
    subject.iter().filter(|word| heading.contains(word)).map(|word| {
        if matches!(word.as_str(), "plugin" | "plugins" | "skill" | "skills") { 2 } else { 1 }
    }).sum()
}

pub fn read_the_manual(args: &[&str]) -> Output {
    let all = sections();
    if args.is_empty() {
        let mut lines = vec![
            crate::context::manual_command::runtime_spelling(&std::env::current_dir().unwrap_or_default()).map_or_else(
                || "The Resolute manual. Ask the operator to restore the running executable in a system binary directory such as /usr/local/bin, expose that executable as resolute on PATH, and restart Resolute before searching it.".to_string(),
                |executable| format!("The Resolute manual. `{executable} manual <words>` prints the sections about them."),
            ),
            String::new(),
        ];
        lines.extend(all.iter().filter(|section| section.level <= 2).map(|section| format!("{}{}", "  ".repeat(section.level.saturating_sub(1)), section.heading)));
        return Output { lines, ok: true };
    }
    let preferred = construction_heading(args);
    let trouble = what_a_trouble_report_is_about(args);
    let mut words: Vec<String> = args.iter().flat_map(|arg| arg.split_whitespace()).map(manual_query_word).collect();
    let package_topic = words.iter().any(|word| matches!(word.as_str(), "plugin" | "plugins" | "skill" | "skills"));
    if !package_topic {
        words = args.iter().map(|word| word.to_lowercase()).collect();
    }
    let topic = preferred.is_none() && package_topic;
    let narrower = topic && words.iter().any(|word| matches!(word.as_str(), "add" | "make" | "create" | "new"));
    if topic {
        words.retain(|word| !matches!(word.as_str(), "how" | "to" | "do" | "i" | "a" | "an" | "the" | "my" | "own" | "can" | "you" | "what" | "whats" | "is" | "in" | "add" | "make" | "create" | "new"));
    }
    let mut found: Vec<(usize, usize, &Section<'_>)> = all
        .iter()
        .enumerate()
        .filter_map(|(at, section)| {
            if preferred == Some(section.heading) { return Some((usize::MAX, at, section)); }
            let named = trouble.as_deref().map_or(0, |subject| how_well_a_trouble_section_names(section, subject));
            if named > 0 { return Some((usize::MAX / 2 + named, at, section)); }
            if narrower && section.heading.contains("quickstart") { return None; }
            let (all_there, in_heading) = mentions_every_word(section, &words);
            let in_heading = if narrower && words.len() > 1 {
                let heading = section.heading.to_lowercase();
                in_heading + words.iter().filter(|word| !matches!(word.as_str(), "plugin" | "plugins" | "skill" | "skills") && heading.contains(word.as_str())).count()
            } else { in_heading };
            all_there.then_some((in_heading, at, section))
        })
        .collect();
    if found.is_empty() {
        return Output {
            lines: vec![
                format!("No section of the manual mentions {}.", args.join(" ")),
                crate::context::manual_command::runtime_spelling(&std::env::current_dir().unwrap_or_default()).map_or_else(
                    || "Try fewer words, or ask the operator to restore the running executable in a system binary directory such as /usr/local/bin, expose that executable as resolute on PATH, and restart Resolute before listing sections.".to_string(),
                    |executable| format!("Run `{executable} manual` for the list of sections, or try fewer words."),
                ),
            ],
            ok: false,
        };
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut lines = Vec::new();
    for (_, _, section) in found.iter().take(MOST_SECTIONS_SHOWN) {
        if lines.len() >= MOST_LINES_SHOWN {
            break;
        }
        lines.push(format!("{} {}", "#".repeat(section.level), section.heading));
        let room = MOST_LINES_SHOWN.saturating_sub(lines.len());
        let body: Vec<&str> = section.body.iter().copied().skip_while(|line| line.trim().is_empty()).collect();
        lines.extend(body.iter().take(room).map(|line| line.to_string()));
        if body.len() > room {
            lines.push(format!("... {} more lines in this section.", body.len() - room));
        }
        lines.push(String::new());
    }
    let more: Vec<&str> = found.iter().skip(MOST_SECTIONS_SHOWN).map(|(_, _, section)| section.heading).collect();
    if !more.is_empty() {
        lines.push(format!("{} more sections mention it:", more.len()));
        lines.extend(more.iter().take(MOST_HEADINGS_NAMED).map(|heading| format!("  {heading}")));
        lines.push("Add a word from one of these headings to read it.".to_string());
    }
    Output { lines, ok: true }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_modifiers_and_missing_packages_keep_their_recipes() {
        let discovery = ["my", "new", "skill", "is", "not", "listed"].join(" ");
        let mut failures = Vec::new();
        for (query, heading) in [
            ("make an mcp server plugin", "## Plugin quickstart: build a plugin"),
            ("build an mcp plugin", "## Plugin quickstart: build a plugin"),
            ("new skill is not listed", "## Skill quickstart: build a skill"),
            (discovery.as_str(), "## Skill quickstart: build a skill"),
            ("new plugin is not showing", "## Plugin quickstart: build a plugin"),
        ] {
            for args in [query.split_whitespace().collect::<Vec<_>>(), vec![query]] {
                let answer = read_the_manual(&args);
                if !answer.ok || answer.lines.first().map(String::as_str) != Some(heading) {
                    failures.push(format!("{query}: expected {heading}, found {:?}", answer.lines.first()));
                }
            }
        }
        assert!(failures.is_empty(), "package construction or discovery lost its recipe: {}", failures.join("; "));
        for query in ["make an mcp server plugin permission", "new skill permission", "add a skill to a session", "make a plugin ask permission", "whats new in plugins"] {
            for args in [query.split_whitespace().collect::<Vec<_>>(), vec![query]] {
                assert_eq!(construction_heading(&args), None, "the control failed: a narrower topic was treated as package construction: {query}");
                let answer = read_the_manual(&args);
                assert!(!answer.lines.first().is_some_and(|line| line.contains("quickstart")), "the control failed: a narrower topic lost precedence: {query}: {:?}", answer.lines.first());
            }
        }
    }

    #[test]
    fn an_mcp_server_request_opens_the_mcp_section() {
        for query in ["create an mcp server", "how to create an MCP server", "build an mcp server", "add an mcp server", "new mcp server", "make an mcp server"] {
            for args in [query.split_whitespace().collect::<Vec<_>>(), vec![query]] {
                let answer = read_the_manual(&args);
                assert!(answer.ok);
                assert_eq!(answer.lines.first().map(String::as_str), Some("## MCP"), "{query}");
                assert!(answer.lines.iter().any(|line| line.contains("mcp_server.enabled")), "{query}: the answer did not read the server configuration");
            }
        }
        assert_eq!(construction_heading(&["mcp", "network", "access"]), None);
        assert_eq!(construction_heading(&["create", "mcp", "server", "token"]), None);
        assert!(read_the_manual(&["build", "a", "plugin"]).lines.first().is_some_and(|line| line.contains("Plugin quickstart")));
    }

    #[test]
    fn troubleshooting_and_apostrophes_keep_their_manual_answers() {
        for (query, heading) in [
            ("new skill not showing", "## Skill quickstart: build a skill"),
            ("added skill not found", "## Skill quickstart: build a skill"),
            ("new plugin not showing", "## Plugin quickstart: build a plugin"),
            ("added plugin missing", "## Plugin quickstart: build a plugin"),
            ("what's new in plugins", "## Plugins"),
            ("what’s new in plugins", "## Plugins"),
            ("new plugin permission not working", "### When a hook or plugin cannot run"),
            ("plugin permission does not work", "### When a hook or plugin cannot run"),
            ("the plugin is broken", "### When a hook or plugin cannot run"),
            ("model request not working", "### When a model request fails"),
        ] {
            for args in [query.split_whitespace().collect::<Vec<_>>(), vec![query]] {
                let answer = read_the_manual(&args);
                assert!(answer.ok, "{query}: {:?}", answer.lines);
                assert_eq!(answer.lines.first().map(String::as_str), Some(heading), "{query}");
            }
        }
    }

    #[test]
    fn a_trouble_report_opens_a_failure_section_only_when_its_heading_names_the_subject() {
        let on_the_server = ["ssh", "not", "working", "on", "my", "server"].join(" ");
        for (query, subject) in [(on_the_server.as_str(), "ssh"), ("sandbox not working in docker", "sandbox")] {
            for args in [query.split_whitespace().collect::<Vec<_>>(), vec![query]] {
                let answer = read_the_manual(&args);
                let first = answer.lines.first().cloned().unwrap_or_default();
                let heading = first.trim_start_matches('#').trim_start().to_lowercase();
                assert!(!(heading.starts_with("when ") && !heading.contains(subject)), "{query}: a short leftover word opened an unrelated failure section: {first}");
            }
        }
        let hook = read_the_manual(&["hook", "not", "working"]);
        assert_eq!(hook.lines.first().map(String::as_str), Some("### When a hook or plugin cannot run"), "the control failed: a trouble report naming a failure heading's subject did not open it");
    }

    #[test]
    fn construction_help_does_not_preempt_a_narrower_plugin_or_skill_topic() {
        for query in ["add a plugin permission", "make a plugin permission", "new plugin permission", "add a skill permission", "whats new in plugins", "what is new in skills", "add a plugin tool", "create a skill manifest"] {
            for args in [query.split_whitespace().collect::<Vec<_>>(), vec![query]] {
                assert_eq!(construction_heading(&args), None, "a topic became construction: {query}");
                let answer = read_the_manual(&args);
                assert!(!answer.lines.first().is_some_and(|line| line.contains("quickstart")), "the manual did not preserve topic precedence: {query}: {:?}", answer.lines);
            }
        }
        for query in ["how do i package a skill", "packaging a plugin", "package a skill", "add a plugin", "make a skill", "build a plugin that returns a greeting"] {
            let heading = if query.contains("plugin") { "Plugin quickstart: build a plugin" } else { "Skill quickstart: build a skill" };
            for args in [query.split_whitespace().collect::<Vec<_>>(), vec![query]] {
                assert_eq!(construction_heading(&args), Some(heading), "construction lost its recipe: {query}");
                let answer = read_the_manual(&args);
                assert_eq!(answer.lines.first().map(String::as_str), Some(format!("## {heading}").as_str()), "{query}");
                assert!(answer.lines.iter().any(|line| line.contains("operator")), "the control did not read the recipe: {query}");
            }
        }
    }

    #[test]
    fn the_manual_answers_from_the_section_that_names_the_words() {
        let listed = read_the_manual(&[]);
        assert!(listed.ok && listed.lines.len() > 20, "the list of sections is missing or short: {:?}", listed.lines.len());
        let rebel = read_the_manual(&["rebel", "overrides"]);
        assert!(rebel.ok, "{:?}", rebel.lines);
        assert!(rebel.lines.iter().any(|line| line.contains("rebel.overrides")), "the sections printed for the words do not carry them: {:?}", &rebel.lines[..rebel.lines.len().min(5)]);
        assert!(rebel.lines.len() <= MOST_LINES_SHOWN + MOST_SECTIONS_SHOWN * 3 + MOST_HEADINGS_NAMED + 4, "the answer is not bounded: {} lines", rebel.lines.len());
        let nothing = read_the_manual(&["zzqqxnotaword"]);
        assert!(!nothing.ok && nothing.lines[0].contains("No section"), "{:?}", nothing.lines);
    }

    fn assert_quickstart(queries: &[&[&str]], heading: &str, required: &[&str]) {
        for query in queries {
            let answer = read_the_manual(query);
            assert!(answer.ok, "{query:?}: {:?}", answer.lines);
            assert_eq!(answer.lines.first().map(String::as_str), Some(heading), "{query:?}");
            let parsed = sections();
            let section = parsed.iter().find(|section| format!("## {}", section.heading) == heading).unwrap();
            let body = section.body.iter().skip_while(|line| line.trim().is_empty()).copied().collect::<Vec<_>>();
            assert!(body.len() < MOST_LINES_SHOWN, "the recipe exceeds the lookup limit");
            let shown = answer.lines.iter().skip(1).take(body.len()).map(String::as_str).collect::<Vec<_>>();
            assert_eq!(shown, body, "the first recipe is incomplete: {query:?}");
            let first = shown.join("\n");
            assert!(!first.contains("more lines in this section"), "the recipe is truncated: {query:?}");
            for text in required {
                assert!(first.contains(*text), "{query:?} lacks {text}: {first}");
            }
        }
        assert!(!read_the_manual(&["zzqqxnotaword"]).ok);
    }

    #[test]
    fn building_a_skill_starts_with_a_complete_quickstart() {
        assert_quickstart(
            &[&["skill"], &["build", "a", "skill"], &["build a skill"], &["skill", "quickstart"]],
            "## Skill quickstart: build a skill",
            &["resolute skills new", "resolute skills test", "resolute skills install", "instructions.md", "expect =", "[skill]", "operator"],
        );
        let answer = read_the_manual(&["skill", "quickstart"]).lines.join("\n");
        let manifest = answer.split_once("```toml\n").unwrap().1.split_once("\n```").unwrap().0;
        crate::contribution::Header::parse("answer-check", manifest).unwrap();
        crate::skills::manifest::load("answer-check", manifest).unwrap();
        crate::skills::install::validate(crate::contribution::Kind::Skill, "answer-check", manifest).unwrap();
    }

    #[test]
    fn building_a_plugin_starts_with_a_complete_quickstart() {
        assert_quickstart(
            &[&["plugin"], &["build", "a", "plugin"], &["build a plugin"], &["plugin", "quickstart"]],
            "## Plugin quickstart: build a plugin",
            &["resolute plugins new", "resolute plugins install ./weather", "[permissions]", "[[tools]]", "tools/list", "test_server.py", "you cannot install"],
        );
        let answer = read_the_manual(&["plugin", "quickstart"]).lines.join("\n");
        let manifest = answer.split_once("```toml\n").unwrap().1.split_once("\n```").unwrap().0;
        crate::contribution::Header::parse("weather", manifest).unwrap();
        let loaded = crate::plugin::manifest::load("weather", manifest, env!("CARGO_PKG_VERSION")).unwrap();
        assert!(loaded.warnings.is_empty());
    }

    #[test]
    fn ordinary_construction_queries_show_a_quickstart_or_its_pointer_on_the_first_screen() {
        let rows: &[(&[&str], &str, &str)] = &[
            (&["plugins"], "## Plugin quickstart: build a plugin", "resolute manual build a plugin"),
            (&["plugin"], "## Plugin quickstart: build a plugin", "resolute manual build a plugin"),
            (&["skills"], "## Skill quickstart: build a skill", "resolute manual build a skill"),
            (&["skill"], "## Skill quickstart: build a skill", "resolute manual build a skill"),
            (&["make", "a", "plugin"], "## Plugin quickstart: build a plugin", "resolute manual build a plugin"),
            (&["create", "a", "skill"], "## Skill quickstart: build a skill", "resolute manual build a skill"),
            (&["write", "a", "plugin"], "## Plugin quickstart: build a plugin", "resolute manual build a plugin"),
            (&["create", "a", "plugin"], "## Plugin quickstart: build a plugin", "resolute manual build a plugin"),
            (&["build", "a", "plugin"], "## Plugin quickstart: build a plugin", "resolute manual build a plugin"),
            (&["make", "a", "skill"], "## Skill quickstart: build a skill", "resolute manual build a skill"),
            (&["write", "a", "skill"], "## Skill quickstart: build a skill", "resolute manual build a skill"),
            (&["build", "a", "skill"], "## Skill quickstart: build a skill", "resolute manual build a skill"),
        ];
        let mut missing = Vec::new();
        for (query, heading, pointer) in rows {
            let answer = read_the_manual(query);
            let screen = answer.lines.iter().take(12).cloned().collect::<Vec<_>>().join("\n");
            if !answer.ok || !(answer.lines.first().is_some_and(|line| line.as_str() == *heading) || screen.contains(*pointer)) {
                missing.push(format!("{query:?}: {screen}"));
            }
        }
        assert!(missing.is_empty(), "construction help is absent from the first screen:\n{}", missing.join("\n\n"));
        let unrelated = read_the_manual(&["rebel", "overrides"]);
        assert!(unrelated.ok && !unrelated.lines.iter().take(12).any(|line| line.contains("quickstart")));
        assert!(!read_the_manual(&["zzqqxnotaword"]).ok);
    }

    #[test]
    fn ordinary_construction_phrasings_start_with_the_complete_recipe() {
        let rows = [
            ("creating a plugin", "## Plugin quickstart: build a plugin"),
            ("develop a plugin", "## Plugin quickstart: build a plugin"),
            ("building a skill", "## Skill quickstart: build a skill"),
            ("how to make a skill", "## Skill quickstart: build a skill"),
            ("how to create a plugin", "## Plugin quickstart: build a plugin"),
            ("making a skill", "## Skill quickstart: build a skill"),
            ("creating a skill", "## Skill quickstart: build a skill"),
            ("building a plugin", "## Plugin quickstart: build a plugin"),
            ("make a skill that checks a proposed commit message", "## Skill quickstart: build a skill"),
            ("custom skill", "## Skill quickstart: build a skill"),
        ];
        let mut failures = Vec::new();
        for (query, heading) in rows {
            let words = query.split_whitespace().collect::<Vec<_>>();
            let answer = read_the_manual(&words);
            if !answer.ok || answer.lines.first().map(String::as_str) != Some(heading) {
                failures.push(format!("{query}: {:?}", answer.lines.first()));
            }
        }
        assert!(failures.is_empty(), "construction routes missing:\n{}", failures.join("\n"));
        for (query, heading) in rows {
            let words = query.split_whitespace().collect::<Vec<_>>();
            assert_quickstart(&[&words], heading, &["operator"]);
            assert_quickstart(&[&[query]], heading, &["operator"]);
        }
    }

    #[test]
    fn the_wider_construction_inventory_keeps_its_existing_answers_or_gets_the_recipe() {
        let rows = [
            ("plugins", "Plugins"),
            ("skills", "Skills"),
            ("create plugin", "Plugin quickstart: build a plugin"),
            ("new plugin", "Plugin quickstart: build a plugin"),
            ("make skill", "Skill quickstart: build a skill"),
            ("build skill", "Skill quickstart: build a skill"),
            ("create skill", "Skill quickstart: build a skill"),
            ("write skill", "Skill quickstart: build a skill"),
            ("new skill", "Skill quickstart: build a skill"),
            ("plugin greeting", "Plugin quickstart: build a plugin"),
            ("skill commit message", "Skills"),
            ("create a new plugin", "Plugin quickstart: build a plugin"),
            ("create a new skill", "Skill quickstart: build a skill"),
            ("making a skill", "Skill quickstart: build a skill"),
            ("creating a plugin", "Plugin quickstart: build a plugin"),
            ("creating a skill", "Skill quickstart: build a skill"),
            ("building a plugin", "Plugin quickstart: build a plugin"),
            ("building a skill", "Skill quickstart: build a skill"),
            ("how to create a plugin", "Plugin quickstart: build a plugin"),
            ("how to make a skill", "Skill quickstart: build a skill"),
            ("plugin quickstart", "Plugin quickstart: build a plugin"),
            ("skill quickstart", "Skill quickstart: build a skill"),
            ("mcp plugin", "Plugin quickstart: build a plugin"),
            ("custom skill", "Skill quickstart: build a skill"),
            ("add a skill", "Skill quickstart: build a skill"),
            ("add a plugin", "Plugin quickstart: build a plugin"),
            ("install a plugin", "Plugin quickstart: build a plugin"),
            ("install a skill", "Skill quickstart: build a skill"),
            ("plugin tool", "What a plugin declares about its own tools"),
            ("build a plugin that returns a greeting", "Plugin quickstart: build a plugin"),
            ("make a skill that checks a proposed commit message", "Skill quickstart: build a skill"),
            ("skill commit", "Skills"),
            ("author a skill", "Skill quickstart: build a skill"),
            ("develop a plugin", "Plugin quickstart: build a plugin"),
        ];
        for (query, heading) in rows {
            let words = query.split_whitespace().collect::<Vec<_>>();
            let answer = read_the_manual(&words);
            assert!(answer.ok, "{query}: {:?}", answer.lines);
            assert_eq!(answer.lines.first().map(String::as_str), Some(format!("{} {heading}", "#".repeat(sections().iter().find(|section| section.heading == heading).unwrap().level)).as_str()), "{query}");
        }
        for query in ["rebel overrides", "plugin tool", "skill commit message", "zzqqxnotaword"] {
            let words = query.split_whitespace().collect::<Vec<_>>();
            let answer = read_the_manual(&words);
            assert!(!answer.lines.first().is_some_and(|line| line.contains("quickstart")), "{query}: {:?}", answer.lines);
        }
    }

    #[test]
    fn long_recipes_do_not_remove_the_manuals_reply_bound() {
        let answer = read_the_manual(&["a"]);
        assert!(answer.ok);
        assert!(answer.lines.iter().any(|line| line.contains("more lines in this section")), "the control did not reach the line ceiling");
        assert!(answer.lines.len() <= MOST_LINES_SHOWN + MOST_SECTIONS_SHOWN * 3 + MOST_HEADINGS_NAMED + 4);
    }
}
