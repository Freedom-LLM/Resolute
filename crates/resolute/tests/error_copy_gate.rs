#[path = "common/shipping.rs"]
mod shipping;

#[path = "common/source.rs"]
mod source;

mod common;

use std::path::{Path, PathBuf};

use common::Fixture;

const WALL: &str = "usage: resolute run";
const PROBE: &str = "__probe_unknown__";

fn is_refusal(text: &str) -> bool {
    text.contains(WALL) || text.contains("Error: `resolute`: `")
}

fn refuses_the_verb(text: &str, verb: &str) -> bool {
    text.contains(WALL) || text.contains(&format!("Error: `resolute`: `{verb}` is not a command"))
}

fn names(text: &str, word: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
        .any(|token| token == word)
}

fn src_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in common::reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn shipping_lines(path: &Path) -> Vec<(usize, String)> {
    source::strip_test_blocks(&common::reads::must_read(path))
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim_start().starts_with("//"))
        .map(|(index, line)| (index + 1, line.to_string()))
        .collect()
}

fn shipping_source(path: &Path) -> String {
    shipping_lines(path)
        .into_iter()
        .map(|(_, line)| line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn collect_shipped(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in common::reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            collect_shipped(&path, out);
            continue;
        }
        let keep = matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("sh" | "toml" | "service" | "socket" | "md" | "conf" | "spec") | None
        );
        if keep {
            out.push(path);
        }
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("the crate lives at <repo>/crates/resolute")
        .to_path_buf()
}

fn root_front_matter(out: &mut Vec<PathBuf>) {
    const UPSTREAM: [&str; 2] = ["Cargo.lock", "LICENSE"];

    let root = repo_root();
    let mut found = 0usize;
    let mut excused: Vec<&str> = Vec::new();
    for entry in std::fs::read_dir(&root)
        .expect("the repository root is readable")
        .flatten()
    {
        let path = entry.path();
        if path.is_dir() {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        if let Some(upstream) = UPSTREAM.iter().find(|named| **named == name) {
            excused.push(upstream);
            continue;
        }
        let keep = matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("md" | "toml" | "sh" | "service" | "conf") | None
        );
        if keep {
            found += 1;
            out.push(path);
        }
    }
    assert!(
        found >= 3,
        "the repository root came to {found} readable files, which cannot be right \
         — this walk has stopped seeing the front matter"
    );
    for named in UPSTREAM {
        assert!(
            excused.contains(&named),
            "`{named}` is excused from this walk and is not at the repository root, so \
             the entry excuses nothing. An exemption that outlives what it excused reads \
             as a decision somebody took, and is not one. Delete it, or name the file \
             where it actually is."
        );
    }
    let crate_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for verbatim in ["LICENSE", "THIRD-PARTY-LICENSES"] {
        assert!(
            crate_root.join(verbatim).is_file(),
            "`{verbatim}` is not beside the crate, and this walk assumes it is somewhere \
             it never reaches"
        );
        assert!(
            !out.iter().any(|path| path.ends_with(verbatim)),
            "`{verbatim}` reached the copy walk. It carries license text reproduced word \
             for word because those terms require it, so no copy rule may ask it to be \
             reworded."
        );
    }
}

fn front_end_sources(dir: &Path, out: &mut Vec<PathBuf>) -> usize {
    let mut found = 0usize;
    for entry in common::reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            found += front_end_sources(&path, out);
            continue;
        }
        if path.extension().is_some_and(|e| e == "tsx" || e == "ts") {
            out.push(path);
            found += 1;
        }
    }
    found
}

fn shipped_surface() -> Vec<PathBuf> {
    let crate_root = Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf();
    let mut files = Vec::new();

    rust_files(&src_root(), &mut files);

    for dir in ["docs", "install", "packaging", "assets", "ops"] {
        collect_shipped(&crate_root.join(dir), &mut files);
    }

    let front = front_end_sources(&repo_root().join("dashboard").join("src"), &mut files);
    assert!(
        front >= 40,
        "the walk read {front} front-end source file(s), so the interface the \
         daemon serves is all but absent from the surface these rules are applied to"
    );
    assert!(
        !files.iter().any(|path| path.ends_with("fonts/OFL.txt")),
        "a font's own license text reached the copy walk. It is reproduced word for \
         word because those terms require it, so no copy rule may ask it to be \
         reworded."
    );

    for named in ["Cargo.toml", "Dockerfile", "README.md"] {
        let path = crate_root.join(named);
        assert!(
            path.is_file(),
            "{} is named here and is not there",
            path.display()
        );
        files.push(path);
    }
    root_front_matter(&mut files);

    files.sort();
    files.dedup();

    assert!(
        files.len() >= 200,
        "the shipped surface came to {} files, which is too few to be the whole \
         product — this walk has stopped seeing something",
        files.len()
    );
    for required in [
        "deps.sh",
        "build-deb.sh",
        "build-rpm.sh",
        "install.sh",
        "sign-release.sh",
        "releasing.md",
        "install.md",
        "quickstart.md",
        "resolute.service",
        "Dockerfile",
        "SECURITY.md",
        "ARCHITECTURE.md",
    ] {
        assert!(
            files
                .iter()
                .any(|p| p.file_name().and_then(|n| n.to_str()) == Some(required)),
            "{required} is not in the shipped surface, so this gate cannot see it"
        );
    }
    for required in [
        crate_root.join("README.md"),
        repo_root().join("README.md"),
        repo_root().join("AUTHORS.md"),
        repo_root().join("dashboard/src/components/SettingsDevices.tsx"),
        repo_root().join("dashboard/src/daemon.ts"),
    ] {
        assert!(
            files.contains(&required),
            "{} is not in the shipped surface, so no copy gate can read it.",
            required.display()
        );
    }
    assert!(
        files
            .iter()
            .any(|p| p.starts_with(crate_root.join("assets"))),
        "no asset file is in the shipped surface, and shipped content lives \
         there"
    );
    files
}

const HOST_TLDS: &[&str] = &[
    "ai", "com", "org", "net", "io", "dev", "app", "cloud", "gov", "edu",
];

fn readable_text(path: &Path, line: &str) -> String {
    if path.extension().is_none_or(|e| e != "rs") {
        return line.to_string();
    }
    let mut out = String::new();
    let mut chars = line.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '/' && chars.peek().map(|(_, n)| *n) == Some('/') {
            out.push(' ');
            out.push_str(&line[i..]);
            return out;
        }
        if c == '"' {
            let mut escaped = false;
            for (_, d) in chars.by_ref() {
                if escaped {
                    escaped = false;
                    continue;
                }
                match d {
                    '\\' => escaped = true,
                    '"' => break,
                    _ => out.push(d),
                }
            }
            out.push(' ');
        }
    }
    out
}

fn bare_hosts_and_emails(path: &Path, line: &str) -> Vec<String> {
    let text = readable_text(path, line);
    let mut out = Vec::new();
    let bytes: Vec<char> = text.chars().collect();
    let is_hostish = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_';

    let mut i = 0;
    while i < bytes.len() {
        if !is_hostish(bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && is_hostish(bytes[i]) {
            i += 1;
        }
        let token: String = bytes[start..i].iter().collect();
        let token = token.trim_matches(['.', '-', '_']).to_string();
        if !token.contains('.') {
            continue;
        }
        let tld = token.rsplit('.').next().unwrap_or("");
        if !HOST_TLDS.contains(&tld.to_ascii_lowercase().as_str()) {
            continue;
        }
        if token
            .split('.')
            .next()
            .is_some_and(|l| l.chars().all(|c| c.is_ascii_digit()))
        {
            continue;
        }
        let host = token.rsplit('@').next().unwrap_or(&token).to_string();
        let mut with_path = host;
        if i < bytes.len() && bytes[i] == '/' {
            let mut j = i;
            while j < bytes.len() && (is_hostish(bytes[j]) || bytes[j] == '/') {
                j += 1;
            }
            let tail: String = bytes[i..j].iter().collect();
            with_path.push_str(&tail);
        }
        out.push(with_path.trim_end_matches(['/', '.']).to_string());
    }
    out
}

fn doc_or_source_lines(path: &Path) -> Vec<(usize, String)> {
    let whole_file = path
        .extension()
        .is_some_and(|e| e == "md" || e == "toml" || e == "sh")
        || path.extension().is_none()
        || matches!(
            path.file_name().and_then(|n| n.to_str()),
            Some("resolute.service") | Some("resolute.socket")
        );
    if whole_file {
        return common::reads::must_read(path)
            .lines()
            .enumerate()
            .map(|(index, line)| (index + 1, line.to_string()))
            .collect();
    }
    shipping_lines(path)
}

fn flags_before_an_argument<'a>(words: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut out = Vec::new();
    for word in words {
        match word.strip_prefix("--") {
            Some(flag) => out.push(flag.to_string()),
            None if is_route_word(word) => {}
            None => break,
        }
    }
    out
}

fn route_after(command: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in command.split_whitespace().skip(1) {
        match is_route_word(word) {
            true => out.push(word.to_string()),
            false => break,
        }
    }
    out
}

fn is_route_word(word: &str) -> bool {
    word.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && word
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn logical_lines(path: &Path) -> Vec<(usize, String)> {
    let mut out: Vec<(usize, String)> = Vec::new();
    let mut open: Option<(usize, usize, String)> = None;

    for (number, line) in shipping_lines(path) {
        let trimmed = line.trim_end();
        let fence = trimmed.trim_start().starts_with("```");
        let unclosed = !fence && trimmed.matches('`').count() % 2 == 1;
        let continued = trimmed.ends_with('\\') || unclosed;
        let body = match trimmed.strip_suffix('\\') {
            Some(body) => body,
            None => match unclosed {
                true => trimmed,
                false => line.as_str(),
            },
        };
        let (start, text) = match open.take() {
            Some((start, last, mut text)) if last + 1 == number => {
                if !text.ends_with(char::is_whitespace) {
                    text.push(' ');
                }
                text.push_str(without_quote_marker(body));
                (start, text)
            }
            Some((start, _, text)) => {
                out.push((start, text));
                (number, body.to_string())
            }
            None => (number, body.to_string()),
        };
        match continued {
            true => open = Some((start, number, text)),
            false => out.push((start, text)),
        }
    }
    if let Some((start, _, text)) = open {
        out.push((start, text));
    }
    out
}

fn without_quote_marker(line: &str) -> &str {
    let mut rest = line.trim_start();
    while let Some(after) = rest.strip_prefix('>') {
        rest = after.trim_start();
    }
    rest
}

fn closed_backticked(line: &str) -> Vec<&str> {
    let parts: Vec<&str> = line.split('`').collect();
    (1..parts.len().saturating_sub(1))
        .step_by(2)
        .map(|index| parts[index].trim())
        .collect()
}

fn is_slash_command(piece: &str) -> bool {
    let Some(rest) = piece.strip_prefix('/') else {
        return false;
    };
    let word = rest.split_whitespace().next().unwrap_or_default();
    !word.is_empty()
        && word.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && word
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn coded(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(at) = rest.find("<code") {
        let after = &rest[at + "<code".len()..];
        let Some(opened) = after.find('>') else {
            rest = after;
            continue;
        };
        let after = &after[opened + 1..];
        let Some(end) = after.find("</code>") else {
            rest = after;
            continue;
        };
        out.push(
            after[..end]
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&amp;", "&")
                .trim()
                .to_string(),
        );
        rest = &after[end..];
    }
    out
}

fn commands_named_in_copy() -> Vec<(String, String)> {
    let mut files = shipped_surface();
    files.sort();

    let mut found: Vec<(String, String)> = Vec::new();
    for path in &files {
        let marked_up = path.extension().is_some_and(|e| e == "tsx" || e == "ts");
        for (number, line) in logical_lines(path) {
            let mut pieces: Vec<String> = closed_backticked(&line)
                .into_iter()
                .map(str::to_string)
                .collect();
            if marked_up {
                pieces.extend(coded(&line));
            }
            for piece in pieces {
                let is_command = piece.starts_with("resolute ") || is_slash_command(&piece);
                if !is_command {
                    continue;
                }
                found.push((piece, format!("{}:{}", path.display(), number)));
            }
        }
    }
    found
}

fn flags_the_source_parses() -> std::collections::BTreeSet<String> {
    let mut files = Vec::new();
    rust_files(&src_root(), &mut files);
    let mut out = std::collections::BTreeSet::new();
    for path in &files {
        let source = shipping_source(path);
        for piece in source.split("\"--") {
            if let Some(name) = piece.split('"').next()
                && !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '-' || c.is_ascii_digit())
            {
                out.insert(name.to_string());
            }
        }
        for call in ["require(\"", "get(\""] {
            for piece in source.split(call).skip(1) {
                if let Some(name) = piece.split('"').next()
                    && !name.is_empty()
                    && name
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c == '-' || c.is_ascii_digit())
                {
                    out.insert(name.to_string());
                }
            }
        }
    }
    out
}

fn copied_manual_topic_is_documented(command: &str) -> bool {
    let query: Vec<&str> = command.split_whitespace().skip(2)
        .map(|word| word.trim_matches(['\'', '"'])).collect();
    resolute::cli::manual_cmd::read_the_manual(&query).ok
}

#[test]
fn copied_manual_topics_must_resolve_to_a_section() {
    assert!(copied_manual_topic_is_documented("resolute manual"));
    assert!(copied_manual_topic_is_documented("resolute manual build a plugin"));
    assert!(!copied_manual_topic_is_documented("resolute manual zzqqxnotaword"), "an unknown manual topic must not be excused as a positional argument");
    assert!(!copied_manual_topic_is_documented("resolute manual ZZQQXNOTAWORD"), "an uppercase missing topic must not become an empty query");
    eprintln!("measured manual listing, plugin topic and two missing-topic refusals");
}

fn copied_route_has_positional_arguments(verb: &str, sub: &str) -> bool {
    verb == "manual" || matches!((verb, sub),
        ("skills", "search") | ("plugins", "new" | "enable" | "disable" | "install" | "remove"))
}

#[test]
fn every_command_the_products_copy_names_is_one_the_binary_answers() {
    let fixture = Fixture::new("errcopy-verbs");
    let named = commands_named_in_copy();
    assert!(
        named.len() > 320,
        "the scanner found {} commands in the whole source tree, which means it \
         is not reading it",
        named.len()
    );

    let mut verdict: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    let mut broken: Vec<String> = Vec::new();
    let mut deeply: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let parsed_flags = flags_the_source_parses();

    for (command, at) in &named {
        let Some(rest) = command.strip_prefix("resolute ") else {
            continue;
        };
        let rest = rest.trim_end_matches('\\');
        let mut words = rest.split_whitespace();
        let Some(verb) = words.next() else { continue };
        let verb = verb.trim_end_matches('\\');
        if let Some(flag) = verb.strip_prefix("--") {
            if !parsed_flags.contains(flag) {
                broken.push(format!(
                    "`{command}` at {at}: nothing in the source parses `--{flag}`"
                ));
            }
            continue;
        }
        if verb.starts_with(['<', '{', '[']) {
            continue;
        }
        let usage = verdict
            .entry(verb.to_string())
            .or_insert_with(|| fixture.cli(&[verb, PROBE]).all())
            .clone();
        if refuses_the_verb(&usage, verb) {
            broken.push(format!("`{command}` at {at}: nothing routes `{verb}`"));
            continue;
        }
        let Some(sub) = words.next() else { continue };
        if sub.starts_with(['<', '{', '[']) {
            continue;
        }
        if let Some(flag) = sub.strip_prefix("--") {
            if !parsed_flags.contains(flag) {
                broken.push(format!(
                    "`{command}` at {at}: nothing in the source parses `--{flag}`"
                ));
            }
            continue;
        }
        if verb == "manual" && !copied_manual_topic_is_documented(command) {
            broken.push(format!("`{command}` at {at}: no manual section answers this topic; update the copied topic or document the section"));
            continue;
        }
        if verb != "manual" && !resolute::cli::subcommands(verb).contains(&sub) && !names(&usage, sub) {
            broken.push(format!(
                "`{command}` at {at}: `{verb}` does not offer `{sub}`"
            ));
            continue;
        }

        let deeper = route_after(command);
        if deeper.len() > 2 {
            let answered = verdict
                .entry(deeper.join(" "))
                .or_insert_with(|| {
                    let argv: Vec<&str> = deeper.iter().map(String::as_str).collect();
                    fixture.cli(&argv).all()
                })
                .clone();
            let unnamed: Vec<&String> = deeper
                .iter()
                .skip(2)
                .filter(|word| !copied_route_has_positional_arguments(verb, sub) && !names(&usage, word))
                .collect();
            if is_refusal(&answered) || !unnamed.is_empty() {
                broken.push(format!(
                    "`{command}` at {at}: `{}` names {unnamed:?}, which `{}` does not offer",
                    deeper.join(" "),
                    deeper[0]
                ));
                continue;
            }
            deeply.insert(deeper.join(" "));
        }

        for flag in flags_before_an_argument(words) {
            if !parsed_flags.contains(&flag) {
                broken.push(format!(
                    "`{command}` at {at}: nothing in the source parses `--{flag}`"
                ));
            }
        }
    }

    assert!(
        deeply.len() >= 6,
        "only {} routes of three words or more were run against the binary, so \
         the copy that names the deepest routes is not being answered by it: {:?}",
        deeply.len(),
        deeply
    );

    assert!(
        broken.is_empty(),
        "Error copy: the next step has to be real, and these point at commands \
         the binary refuses:\n  {}",
        broken.join("\n  ")
    );
}

const PLATFORM_SLASH: &str = "/resolute";

fn platform_slash_is_answered(name: &str, subject: &str) -> bool {
    let payload = serde_json::json!({ "command": name, "text": subject });
    resolute::agents::slack::command_from(&payload).is_some()
}

fn platform_slash_parts(command: &str) -> (&str, Option<&str>) {
    match command.split_once(' ') {
        Some((name, subject)) => (name, Some(subject)),
        None => (command, None),
    }
}

fn skills_named_in_manual_examples() -> Vec<resolute::skills::manifest::SkillManifest> {
    let manual = common::reads::must_read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/manual.md"));
    manual.split("```toml\n").skip(1).filter_map(|tail| {
        let text = tail.split("\n```").next()?;
        let document: toml_edit::DocumentMut = text.parse().ok()?;
        let name = document.get("skill")?.get("name")?.as_str()?;
        resolute::skills::manifest::load(name, text).ok()
    }).collect()
}

#[test]
fn a_documented_skill_is_parsed_and_an_undeclared_slash_stays_unknown() {
    let skills = skills_named_in_manual_examples();
    let first = skills.first().expect("the manual carries a complete skill manifest");
    let mut menu = resolute::cli::ui::statusbar::Menu::new(Vec::new(), Vec::new(), Vec::new());
    let command = format!("/{}", first.name);
    assert!(names_a_documented_skill(&command, &skills), "{command} is not read as the manual's own skill");
    assert!(!names_a_documented_skill("/unlisted-manual-example", &skills), "an undeclared name was read as a documented skill");
    assert!(matches!(resolute::cli::slash::run("/unlisted-manual-example", &mut menu, &[], &skills),
        resolute::cli::slash::Effect::Say(text) if text.contains("is not a command")));
}

fn said_to_a_chat(at: &str) -> bool {
    let Some((path, line)) = at.rsplit_once(':') else { return false };
    let Ok(line) = line.parse::<usize>() else { return false };
    let text = common::reads::must_read(std::path::Path::new(path));
    let said = text.lines().nth(line.saturating_sub(1)).unwrap_or_default();
    !path.contains("/src/cli/slash") && (said.contains("chat") || said.contains("conversation"))
}

fn names_a_documented_skill(first: &str, skills: &[resolute::skills::manifest::SkillManifest]) -> bool {
    first.strip_prefix('/').is_some_and(|typed| skills.iter().any(|skill| skill.name == typed))
}

#[test]
fn every_slash_command_the_products_copy_names_is_parsed() {
    let example_skills = skills_named_in_manual_examples();
    assert!(!example_skills.is_empty(), "no valid skill example reached the slash oracle");
    let mut menu = resolute::cli::ui::statusbar::Menu::new(Vec::new(), Vec::new(), Vec::new());
    let mut broken: Vec<String> = Vec::new();
    let mut checked = 0;
    let mut platform = 0;
    let mut chat = 0;

    let named = commands_named_in_copy();

    for (command, at) in &named {
        if !command.starts_with('/') {
            continue;
        }
        checked += 1;
        let (name, subject) = platform_slash_parts(command);
        if name == PLATFORM_SLASH {
            if let Some(subject) = subject {
                platform += 1;
                if !platform_slash_is_answered(name, subject) {
                    broken.push(format!(
                        "`{command}` at {at}: the connector does not answer it"
                    ));
                }
            }
            continue;
        }
        let first = command.split_whitespace().next().unwrap_or_default();
        if [resolute::daemon::platforms::A_NEW_CONVERSATION, resolute::daemon::platforms::A_STATUS].contains(&first) && said_to_a_chat(at) {
            chat += 1;
            continue;
        }
        if names_a_documented_skill(first, &example_skills) {
            continue;
        }
        if let resolute::cli::slash::Effect::Say(text) =
            resolute::cli::slash::run(first, &mut menu, &[], &example_skills)
            && text.contains("is not a command")
        {
            broken.push(format!("`{command}` at {at}"));
        }
    }

    assert!(checked > 0, "no slash command in the copy was checked");
    assert!(chat > 0, "no chat reply named the chat's own `/new`, so the chat branch of this gate proves nothing");
    assert!(
        platform > 1,
        "only {platform} of the connector's slash commands reached the \
         connector's own parser, so that half of this gate proves nothing"
    );
    assert!(
        broken.is_empty(),
        "Error copy: the product's own copy tells the operator to type these and \
         the parser does not know them:\n  {}",
        broken.join("\n  ")
    );
}

#[test]
fn control_an_invented_command_is_refused_by_every_oracle() {
    let fixture = Fixture::new("errcopy-control");
    let run = fixture.cli(&["definitely-not-a-resolute-command", PROBE]);
    assert!(
        is_refusal(&run.all()),
        "the CLI oracle does not refuse an invented verb, so the copy check \
         above proves nothing:\n{}",
        run.all()
    );
    assert!(is_refusal(resolute::cli::help_cmd::COMMANDS));
    assert!(
        refuses_the_verb(&run.all(), "definitely-not-a-resolute-command"),
        "the routing oracle does not refuse an invented verb:\n{}",
        run.all()
    );
    let routed = fixture.cli(&["session", PROBE]).all();
    assert!(
        is_refusal(&routed) && !refuses_the_verb(&routed, "session"),
        "a verb the binary routes is read as unrouted because its subcommand was refused:\n{routed}"
    );

    let mut menu = resolute::cli::ui::statusbar::Menu::new(Vec::new(), Vec::new(), Vec::new());
    let resolute::cli::slash::Effect::Say(text) =
        resolute::cli::slash::run("/definitelynotacommand", &mut menu, &[], &[])
    else {
        panic!("an unknown slash command must be answered, not acted on");
    };
    assert!(
        text.contains("is not a command"),
        "the slash oracle does not refuse an invented name:\n{text}"
    );

    assert!(
        !platform_slash_is_answered(PLATFORM_SLASH, "definitely-not-a-subcommand"),
        "the connector oracle does not refuse an invented subcommand, so the \
         copy check above proves nothing"
    );
    assert!(
        !platform_slash_is_answered("/definitelynotours", "status"),
        "the connector oracle answers another app's slash command"
    );
}

const SURFACES: &[&str] = &["screen.error(", "screen.warn("];

#[derive(Debug, PartialEq, Eq)]
enum Message {
    Explained,
    OnlyPlaceholders,
    Passthrough,
}

fn prose_of(literal: &str) -> String {
    let mut out = String::new();
    let mut depth: u32 = 0;
    for ch in literal.chars() {
        match ch {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out
}

const MIN_PROSE: usize = 12;

fn classify(argument: &str, constants: &std::collections::BTreeMap<String, String>) -> Message {
    if let Some(rest) = argument.split_once('"') {
        let literal = rest.1.split('"').next().unwrap_or_default();
        if prose_of(literal).trim().len() >= MIN_PROSE {
            return Message::Explained;
        }
        return Message::OnlyPlaceholders;
    }
    let name: String = argument
        .chars()
        .skip_while(|c| !c.is_ascii_uppercase())
        .take_while(|c| c.is_ascii_uppercase() || *c == '_' || c.is_ascii_digit())
        .collect();
    if name.len() > 3
        && let Some(literal) = constants.get(&name)
    {
        if prose_of(literal).trim().len() >= MIN_PROSE {
            return Message::Explained;
        }
        return Message::OnlyPlaceholders;
    }
    Message::Passthrough
}

fn message_constants() -> std::collections::BTreeMap<String, String> {
    let mut files = Vec::new();
    rust_files(&src_root(), &mut files);
    let mut out = std::collections::BTreeMap::new();
    for path in &files {
        let source = shipping_source(path);
        for line in source.lines() {
            let Some(rest) = line
                .trim()
                .strip_prefix("pub const ")
                .or_else(|| line.trim().strip_prefix("const "))
            else {
                continue;
            };
            let Some((name, value)) = rest.split_once(':') else {
                continue;
            };
            let Some(literal) = value.split_once('"').and_then(|(_, r)| r.rsplit_once('"')) else {
                continue;
            };
            out.insert(name.trim().to_string(), literal.0.to_string());
        }
    }
    out
}

fn unclosed_literal(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut open = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b'"' => open = !open,
            _ => {}
        }
        i += 1;
    }
    open
}

fn error_surfaces() -> Vec<(String, String, Message)> {
    let constants = message_constants();
    let mut files = Vec::new();
    rust_files(&src_root(), &mut files);
    files.sort();

    let mut out = Vec::new();
    for path in &files {
        let lines = shipping_lines(path);
        for (number, line) in &lines {
            let (number, line) = (*number, line.as_str());
            for surface in SURFACES {
                let Some(at) = line.find(surface) else {
                    continue;
                };
                let mut argument = line[at + surface.len()..].to_string();
                let mut ahead = number;
                while !argument.contains('"')
                    && (argument.trim().is_empty() || argument.trim_end().ends_with('('))
                {
                    let Some((_, next)) = lines.iter().find(|(n, _)| *n == ahead + 1) else {
                        break;
                    };
                    argument.push_str(next.trim_start());
                    ahead += 1;
                }
                while unclosed_literal(&argument) {
                    let Some((_, next)) = lines.iter().find(|(n, _)| *n == ahead + 1) else {
                        break;
                    };
                    argument.push(' ');
                    argument.push_str(next.trim_start());
                    ahead += 1;
                }
                out.push((
                    format!("{}:{}", path.display(), number),
                    line.trim().to_string(),
                    classify(&argument, &constants),
                ));
            }
        }
    }
    out
}

#[test]
fn no_user_facing_error_is_only_a_placeholder() {
    let surfaces = error_surfaces();
    assert!(
        surfaces.len() > 20,
        "only {} error surfaces were read, so the scanner is not finding them",
        surfaces.len()
    );
    let bare: Vec<String> = surfaces
        .iter()
        .filter(|(_, _, kind)| *kind == Message::OnlyPlaceholders)
        .map(|(at, line, _)| format!("{at} — {line}"))
        .collect();
    assert!(
        bare.is_empty(),
        "Error copy: these hand the operator whatever the layer below said and \
         explain nothing about their situation:\n  {}",
        bare.join("\n  ")
    );
}

const PASSTHROUGH_CEILING: usize = 11;

#[test]
fn the_error_surfaces_this_gate_cannot_read_do_not_grow() {
    let passthrough: Vec<String> = error_surfaces()
        .iter()
        .filter(|(_, _, kind)| *kind == Message::Passthrough)
        .map(|(at, line, _)| format!("{at} — {line}"))
        .collect();
    println!(
        "--- {} error surfaces carry a message built elsewhere ---",
        passthrough.len()
    );
    for one in &passthrough {
        println!("{one}");
    }
    assert!(
        passthrough.len() <= PASSTHROUGH_CEILING,
        "{} error surfaces pass a message through from elsewhere, and the \
         ceiling is {PASSTHROUGH_CEILING}. It may only shrink: give the new one \
         its own words, or move the obligation to whatever builds the string \
         and lower this number.\n  {}",
        passthrough.len(),
        passthrough.join("\n  ")
    );
}

#[test]
fn control_the_classifier_rejects_a_passthrough_and_accepts_a_real_message() {
    let none = std::collections::BTreeMap::new();
    for bad in [
        "&format!(\"{err}\"))?;",
        "&format!(\"{err:?}\"))?;",
        "&format!(\"failed: {e}\"))?;",
    ] {
        assert_eq!(classify(bad, &none), Message::OnlyPlaceholders, "{bad}");
    }
    for good in [
        "&format!(\"Your cabinet could not be read, so nothing was changed: {err}\"))?;",
        "\"No model is configured. Run `resolute setup model` to add one.\")?;",
    ] {
        assert_eq!(classify(good, &none), Message::Explained, "{good}");
    }
    assert_eq!(classify("&message)?;", &none), Message::Passthrough);

    let mut constants = std::collections::BTreeMap::new();
    constants.insert(
        "GOOD_NOTICE".to_string(),
        "The chain is exhausted; every configured model refused.".to_string(),
    );
    constants.insert("BAD_NOTICE".to_string(), "{err}".to_string());
    assert_eq!(
        classify("crate::gateway::fallback::GOOD_NOTICE);", &constants),
        Message::Explained
    );
    assert_eq!(
        classify("crate::gateway::fallback::BAD_NOTICE);", &constants),
        Message::OnlyPlaceholders
    );
    assert!(
        message_constants().len() > 20,
        "the constant reader found almost nothing, so the check above is inert"
    );
}

struct Failure {
    what: &'static str,
    args: &'static [&'static str],
    names: &'static [&'static str],
    next: &'static [&'static str],
}

#[test]
fn gate_real_failures_say_what_happened_and_what_to_do_next() {
    const FAILURES: &[Failure] = &[
        Failure {
            what: "a session id that does not exist",
            args: &["log", "s_definitely_not_a_session"],
            names: &["s_definitely_not_a_session"],
            next: &["resolute sessions"],
        },
        Failure {
            what: "resuming a session that does not exist",
            args: &["resume", "s_definitely_not_a_session"],
            names: &["s_definitely_not_a_session"],
            next: &["resolute sessions"],
        },
        Failure {
            what: "a skill that is not installed",
            args: &["skills", "show", "definitely-not-a-skill"],
            names: &["definitely-not-a-skill"],
            next: &["resolute skills list"],
        },
    ];

    let fixture = Fixture::new("errcopy-real");
    let mut wrong: Vec<String> = Vec::new();
    for failure in FAILURES {
        let run = fixture.cli(failure.args);
        let said = run.all();
        println!("--- {} ---\n{}", failure.what, said.trim());
        assert!(
            !said.contains(WALL),
            "{}: the binary answered the usage wall rather than failing on its \
             own terms:\n{said}",
            failure.what
        );
        for word in failure.names {
            if !said.contains(word) {
                wrong.push(format!(
                    "{}: the message never names `{word}`, so it does not say \
                     WHAT happened:\n{said}",
                    failure.what
                ));
            }
        }
        if !failure.next.iter().any(|step| said.contains(step)) {
            wrong.push(format!(
                "{}: the message names none of {:?}, so it does not say what to \
                 do NEXT:\n{said}",
                failure.what, failure.next
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "Error copy is a correctness property, not a style preference:\n\n{}",
        wrong.join("\n\n")
    );
}

#[derive(Debug, PartialEq, Eq)]
enum Verdict<'a> {
    Example,
    Recorded(&'a str),
    Refused(&'a str),
    Stranger,
}

fn judge_host(host_and_path: &str) -> Verdict<'static> {
    let lowered = host_and_path.to_ascii_lowercase();
    let host_and_path: &str = &lowered;
    let host = host_and_path.split('/').next().unwrap_or("");
    if let Some((_, why)) = HOSTS_IN_USE.iter().find(|(entry, _)| {
        HOSTS_THAT_DO_NOT_EXIST.iter().any(|(refused, _)| entry.starts_with(refused))
            && (host_and_path == *entry || host_and_path.starts_with(&format!("{entry}/")))
    }) {
        return Verdict::Recorded(why);
    }
    if let Some((_, why)) = HOSTS_THAT_DO_NOT_EXIST.iter().find(|(entry, _)| {
        host_and_path.starts_with(entry) || host == *entry || host.ends_with(&format!(".{entry}"))
    }) {
        return Verdict::Refused(why);
    }
    if is_a_reserved_example(host) {
        return Verdict::Example;
    }
    if HOSTS_WHOSE_PATHS_ARE_STILL_A_DECISION.contains(&host)
        && host_and_path != host
        && !HOSTS_IN_USE
            .iter()
            .any(|(entry, _)| host_and_path == *entry)
    {
        return Verdict::Stranger;
    }
    if let Some((_, why)) = HOSTS_IN_USE
        .iter()
        .find(|(entry, _)| host == *entry || host_and_path.starts_with(entry))
    {
        return Verdict::Recorded(why);
    }
    Verdict::Stranger
}

const HOSTS_WHOSE_PATHS_ARE_STILL_A_DECISION: &[&str] = &["github.com"];

const HOSTS_THAT_DO_NOT_EXIST: &[(&str, &str)] = &[
    (
        "github.com/freedom-llm",
        "the account Resolute is published under, where one address alone is decided: \
         the releases of the Resolute repository, recorded in the list below. Any \
         other path under the account is a plausible-looking guess, the easiest kind \
         to write down by mistake. Do not name it, do not allowlist it, do not download from it.",
    ),
    (
        "resolute.ai",
        "another company's domain - resolute.ai redirects to researchsolutions.com/resolute. \
         Not the project's, never a placeholder, and never a host to fetch anything from.",
    ),
];

const RELEASE_LOCATION: &str = "github.com/freedom-llm/resolute/releases";

const HOSTS_IN_USE: &[(&str, &str)] = &[
    ("openssh.com", "OpenSSH algorithm and SFTP extension identifiers use this protocol namespace; these names are compared locally and are never network destinations."),
    (
        "ts.net",
        "the public Tailscale suffix excluded from private DNS search rules unless a specific operator search domain qualifies.",
    ),
    (
        "git-lfs.github.com/spec/v1",
        "the fixed first line of every Git LFS pointer file. A shared project checks \
         that each media or large file was stored as such a pointer; it is a format \
         identifier, compared as text and never fetched.",
    ),
    (
        "cdn.discordapp.com",
        "where Discord serves a file a person attaches to a message; the Discord \
         connector fetches an allowed person's attachment only from Discord's own \
         attachment hosts, so the host is named to refuse every other one.",
    ),
    (
        "media.discordapp.net",
        "Discord's second attachment host, named for the same reason as \
         cdn.discordapp.com.",
    ),
    (
        "files.slack.com",
        "where Slack serves a file shared in a conversation; the Slack connector \
         fetches an allowed person's file only from this host, with the bot token.",
    ),
    (
        "html.duckduckgo.com",
        "the search page WebSearch falls back to when no search provider is \
         configured and no local engine answers; it needs no key.",
    ),
    (
        "duckduckgo.com",
        "the domain of that fallback search page, named where the fallback is \
         described.",
    ),
    (
        RELEASE_LOCATION,
        "where Resolute is released: the default RESOLUTE_RELEASE_BASE_URL of \
         ops/build-release.sh and ops/sign-release.sh, and the address the install \
         guide's one-command install fetches from. Resolute is published on GitHub \
         only, as releases of Freedom-LLM/Resolute.",
    ),
    (
        "github.com/rust-lang/crates.io-index",
        "the registry index cargo resolves every crate against, named in the \
         dependency policy so that a crate from anywhere else is refused. It is the \
         address the toolchain already uses, not one this project publishes under, \
         and naming it is what makes the refusal of every other source meaningful.",
    ),
    (
        "freedomllm.ai",
        "the project's own domain, and the one the security policy publishes its \
         reporting mailbox under",
    ),
    (
        "github.com",
        "the host ops/publish-release.sh requires a release base address to be on, \
         because it publishes to GitHub only. Every path under it stays a decision - \
         see the list above this one.",
    ),
    (
        "api.github.com",
        "GitHub's REST API, through which ops/publish-release.sh creates the release \
         for a tag and uploads its assets, with the publishing token",
    ),
    ("api.anthropic.com", "a provider endpoint the gateway names"),
    ("openrouter.ai", "a provider endpoint the gateway names"),
    (
        "generativelanguage.googleapis.com",
        "a provider endpoint the gateway names",
    ),
    ("api.openai.com", "a provider endpoint the gateway names"),
    ("api.search.brave.com", "a declared web-search backend"),
    ("api.tavily.com", "a declared web-search backend"),
    ("api.exa.ai", "a declared web-search backend"),
    ("api.parallel.ai", "a declared web-search backend"),
    ("api.firecrawl.dev", "a declared web-search backend"),
    (
        "slack.com/api",
        "Slack's Web API, which the connector calls",
    ),
    ("api.deepseek.com", "a provider endpoint"),
    ("api.x.ai", "a provider endpoint"),
    ("api.z.ai", "a provider endpoint"),
    ("api.moonshot.ai", "a provider endpoint"),
    (
        "api.telegram.org",
        "the Telegram bot API a platform channel speaks",
    ),
    (
        "t.me",
        "Telegram's own deep-link host: the one-tap link Settings shows for pairing the operator's private chat opens the bot there",
    ),
    ("discord.com", "the Discord API a platform channel speaks"),
    (
        "gateway.discord.gg",
        "Discord's WebSocket gateway - that channel has no polling API, so \
         this is the only way to reach it",
    ),
    (
        "z.ai",
        "the provider's own name in the catalog label, not a link",
    ),
    (
        "docker.io",
        "Docker Hub, where ops/verify-*-in-container.sh pulls the base images it \
         runs the sandbox proofs inside",
    ),
    (
        "files.pythonhosted.org",
        "the Python Package Index's file host, from which \
         ops/verify-plugin-egress-in-container.sh fetches the MCP SDK wheels \
         pinned by sha256 in ops/plugin-sdk-wheels.txt, on the maintainer's \
         host, before the container installs them with no index",
    ),
    (
        "oraclecloud.com",
        "the chassis asset tag Oracle Cloud's firmware reports in \
         /sys/class/dmi/id, which setup compares to recognize a cloud server; \
         a value read on the machine, never a link or an address fetched",
    ),
];

fn is_a_reserved_example(host: &str) -> bool {
    const RESERVED: &[&str] = &[
        "example.com",
        "example.org",
        "example.net",
        "example.edu",
        "localhost",
        "127.0.0.1",
        "0.0.0.0",
        "[::1]",
        "::1",
    ];
    let bare = host.split(':').next().unwrap_or(host);
    RESERVED
        .iter()
        .any(|r| bare == *r || bare.ends_with(&format!(".{r}")))
        || bare.ends_with(".example")
        || bare.ends_with(".invalid")
        || bare.ends_with(".test")
        || bare.ends_with(".localhost")
        || host.starts_with('{')
        || host.starts_with('*')
        || host.starts_with('$')
        || !host.contains('.')
        || host.is_empty()
}

fn scan_for_strangers(files: &[PathBuf]) -> Vec<String> {
    let mut strangers: Vec<String> = Vec::new();
    for path in files {
        for (number, line) in doc_or_source_lines(path) {
            for candidate in bare_hosts_and_emails(path, &line) {
                match judge_host(&candidate) {
                    Verdict::Example | Verdict::Recorded(_) => {}
                    Verdict::Refused(why) => strangers.push(format!(
                        "{}:{number}  {candidate}  <- {why}",
                        path.display()
                    )),
                    Verdict::Stranger => {
                        strangers.push(format!("{}:{number}  {candidate}", path.display()))
                    }
                }
            }
            let mut rest = line.as_str();
            while let Some(at) = rest.find(['h', 'w']) {
                rest = &rest[at..];
                let scheme = if rest.starts_with("https://") {
                    8
                } else if rest.starts_with("http://") {
                    7
                } else if rest.starts_with("wss://") {
                    6
                } else if rest.starts_with("ws://") {
                    5
                } else {
                    rest = &rest[1..];
                    continue;
                };
                let tail = &rest[scheme..];
                let end = tail
                    .find(|c: char| {
                        c.is_whitespace()
                            || matches!(c, '"' | '`' | '\\' | ')' | '>' | ',' | ';' | '\'')
                    })
                    .unwrap_or(tail.len());
                let url = &tail[..end];
                rest = &tail[end.max(1)..];

                let host_and_path = url.trim_end_matches(['/', '.']);
                match judge_host(host_and_path) {
                    Verdict::Example | Verdict::Recorded(_) => {}
                    Verdict::Refused(why) => strangers.push(format!(
                        "{}:{number}  {host_and_path}  <- {why}",
                        path.display()
                    )),
                    Verdict::Stranger => {
                        strangers.push(format!("{}:{number}  {host_and_path}", path.display()))
                    }
                }
            }
        }
    }

    strangers.sort();
    strangers.dedup();
    strangers
}

fn whole_surface() -> Vec<PathBuf> {
    let files = shipped_surface();
    assert!(
        files.len() >= 200,
        "the walk produced {} files. A gate that reads nothing passes for ever.",
        files.len()
    );
    files
}

#[test]
fn no_shipping_copy_names_a_host_the_project_does_not_use() {
    let strangers = scan_for_strangers(&whole_surface());
    assert!(
        strangers.is_empty(),
        "shipping copy names {} host(s) that are neither a reserved example nor \
         on the list of places the project uses. Either add it to \
         `HOSTS_IN_USE` with the reason - which is a decision somebody makes \
         once and records - or use a reserved example domain so a reader who \
         tries it learns immediately that it was an example:\n  {}",
        strangers.len(),
        strangers.join("\n  ")
    );
}

fn names_refused_host(line: &str, refused: &str) -> bool {
    let lowered = line.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = lowered[from..].find(refused) {
        let start = from + at;
        let ok = start == 0
            || !lowered[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        let named: String = lowered[start..]
            .chars()
            .take_while(|c| !c.is_whitespace() && !matches!(c, '"' | '`' | '\\' | ')' | '>' | ',' | ';' | '\'' | '}' | '*'))
            .collect();
        if ok && !matches!(judge_host(named.trim_end_matches(['/', '.'])), Verdict::Recorded(_)) {
            return true;
        }
        from = start + 1;
    }
    false
}

#[test]
fn every_tool_a_shipped_manifest_names_is_a_real_tool() {
    let manifests: Vec<PathBuf> = shipped_surface()
        .into_iter()
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("toml"))
        .filter(|p| p.components().any(|c| c.as_os_str() == "assets"))
        .collect();
    assert!(
        !manifests.is_empty(),
        "no shipped manifest was found — this gate is reading nothing"
    );

    let mut unknown = Vec::new();
    let mut checked = 0usize;
    for path in &manifests {
        let text = common::reads::must_read(path);
        for (index, line) in text.lines().enumerate() {
            let trimmed = line.trim_start();
            if trimmed.starts_with('#') {
                continue;
            }
            if !(trimmed.starts_with("allowed_tools") || trimmed.starts_with("disallowed_tools")) {
                continue;
            }
            for name in line.split('"').skip(1).step_by(2) {
                checked += 1;
                if !resolute::tools::NATIVE
                    .iter()
                    .any(|t| t.name.eq_ignore_ascii_case(name))
                {
                    unknown.push(format!("{}:{}  {name}", path.display(), index + 1));
                }
            }
        }
    }
    assert!(
        checked >= 6,
        "only {checked} tool names were read out of {} manifest(s). This gate has \
         stopped seeing the declarations.",
        manifests.len()
    );
    assert!(
        unknown.is_empty(),
        "{} tool name(s) in shipped manifests match no tool the product has. \
         `permits_tool` compares case-insensitively, so this is not a style \
         point: on `allowed_tools` it is a denial, and on `disallowed_tools` it \
         is a permission nobody meant to grant:\n  {}",
        unknown.len(),
        unknown.join("\n  ")
    );
}

#[test]
fn control_the_manifest_tool_check_would_catch_a_misspelling() {
    let known = |name: &str| {
        resolute::tools::NATIVE
            .iter()
            .any(|t| t.name.eq_ignore_ascii_case(name))
    };
    for real in ["read", "GREP", "WebFetch", "memory", "todo", "bash"] {
        assert!(known(real), "{real} should resolve to a tool and does not");
    }
    for wrong in [
        "web_fetch",
        "web_search",
        "send_message",
        "code_exec",
        "notatool",
    ] {
        assert!(!known(wrong), "{wrong} should resolve to nothing and does");
    }
    assert!(
        resolute::tools::NATIVE.len() >= 20,
        "the tool surface came to {} entries, which is too few to be all of them",
        resolute::tools::NATIVE.len()
    );
}

fn version_stem() -> String {
    let version = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("VERSION"))
        .expect("VERSION must be readable")
        .trim()
        .to_string();
    assert!(!version.is_empty(), "VERSION is empty");
    version.split('-').next().unwrap_or(&version).to_string()
}

fn line_hard_codes_version(line: &str, stem: &str) -> bool {
    line.contains(&format!("resolute-v{stem}"))
        || line.contains(&format!("resolute_{stem}"))
        || line.contains(&format!("resolute-{stem}"))
}

fn documents_hard_coding_version(files: &[PathBuf]) -> Vec<String> {
    let stem = version_stem();
    let mut found = Vec::new();
    for path in files {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if matches!(name, "Cargo.toml" | "VERSION" | "Cargo.lock") {
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        let text = common::reads::must_read(path);
        for (index, line) in text.lines().enumerate() {
            if line_hard_codes_version(line, &stem) {
                found.push(format!("{}:{}  {}", path.display(), index + 1, line.trim()));
            }
        }
    }
    found
}

#[test]
fn no_shipped_document_hard_codes_the_version() {
    let found = documents_hard_coding_version(&whole_surface());
    assert!(
        found.is_empty(),
        "{} shipped documentation line(s) name an artifact carrying the current \
         version. Write `<version>` instead — a number here is correct only until \
         the next bump:\n  {}",
        found.len(),
        found.join("\n  ")
    );
}

#[test]
fn control_the_version_check_would_catch_a_hard_coded_one() {
    let stem = version_stem();
    assert!(
        stem.contains('.'),
        "the version stem is {stem:?}, which would make the rule match nothing"
    );
    let manifest =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
            .expect("the crate manifest must be readable");
    let declared = manifest
        .lines()
        .find_map(|l| l.strip_prefix("version = \""))
        .and_then(|l| l.split('"').next())
        .expect("the crate manifest must declare a version");
    assert!(
        declared.starts_with(&stem),
        "VERSION's stem is {stem:?} but Cargo.toml declares {declared:?}. Either \
         the two have drifted or version_stem is not reading VERSION."
    );

    let planted = [
        format!("sha256sum resolute-v{stem}-x86_64-linux-musl"),
        format!("sudo dpkg -i resolute_{stem}_amd64.deb"),
        format!("dnf install resolute-{stem}.x86_64.rpm"),
    ];
    let innocent = [
        "sha256sum resolute-v<version>-x86_64-linux-musl".to_string(),
        "release signing".to_string(),
        "version = \"1.0.0\"".to_string(),
        "bind 127.0.0.1".to_string(),
    ];

    let doc = resolute::storage::scratch::root().join(format!(
        "resolute_version_control_{}.md",
        std::process::id()
    ));
    let mut body = String::new();
    for line in planted.iter().chain(innocent.iter()) {
        body.push_str(line);
        body.push('\n');
    }
    std::fs::write(&doc, &body).expect("the control must be able to write its own input");

    let found = documents_hard_coding_version(std::slice::from_ref(&doc));
    let _ = std::fs::remove_file(&doc);

    assert_eq!(
        found.len(),
        planted.len(),
        "the scan reported {} line(s) over {} planted and {} innocent. Either a \
         spelling is invisible to it or it fires on a placeholder:\n  {}",
        found.len(),
        planted.len(),
        innocent.len(),
        found.join("\n  ")
    );
}

fn documented_paths(files: &[PathBuf]) -> Vec<(PathBuf, usize, String)> {
    let mut out = Vec::new();
    for path in files {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !matches!(ext, "md" | "toml") {
            continue;
        }
        let text = common::reads::must_read(path);
        for (index, line) in text.lines().enumerate() {
            for token in closed_backticked(line) {
                if token.is_empty() || token.contains(' ') || !token.contains('/') {
                    continue;
                }
                if token.starts_with('/')
                    || token.starts_with('~')
                    || token.starts_with('$')
                    || token.starts_with("http")
                    || token.chars().any(|c| "<>*{}|\"'()[]=,".contains(c))
                {
                    continue;
                }
                let is_file = [
                    ".rs", ".sh", ".md", ".toml", ".py", ".txt", ".service", ".socket", ".lock",
                ]
                .iter()
                .any(|e| token.ends_with(e));
                if !is_file {
                    continue;
                }
                out.push((path.clone(), index + 1, token.to_string()));
            }
        }
    }
    out
}

const PATHS_PRODUCED_NOT_COMMITTED: &[(&str, &str)] = &[
    ("weather/resolute.toml", "created in the operator project by the copyable plugin quickstart; the complete file content is in the manual"),
    ("weather/server.py", "created in the operator project by the copyable plugin quickstart; the complete file content is in the manual"),
    ("weather/test_server.py", "created in the operator project by the copyable plugin quickstart; the complete file content is in the manual"),
    ("weather/requirements.txt", "created in the operator project by the copyable plugin quickstart; the complete file content is in the manual"),
    ("answer-check/resolute.toml", "created in the operator project by the copyable skill quickstart; the complete file content is in the manual"),
    ("answer-check/instructions.md", "created in the operator project by the copyable skill quickstart; the complete file content is in the manual"),
    ("answer-check/evals/first-case.toml", "created in the operator project by the copyable skill quickstart; the complete file content is in the manual"),
    (
        "target/ambiguous-names.txt",
        "written by the reachability walk in the test suite. It is the list of \
         names too ambiguous for 'called' to be evidence, and it is documented \
         because a reader has to know where the walk puts its own blind spots — \
         but it is a build product and a checkout does not have it",
    ),
    (
        "dist/latest.txt",
        "written by ops/sign-release.sh at release; it is the file the installer \
         reads to resolve 'latest', and it does not exist in a checkout",
    ),
    (
        ".resolute/project.toml",
        "the definition Resolute writes inside an operator's project folder when the project \
         is made; it names a file in that folder, never one in this repository",
    ),
    (
        ".resolute/context.md",
        "the standing instructions Resolute writes inside an operator's project folder when \
         the project is made; it names a file in that folder, never one in this repository",
    ),
    (
        "dist/install.sh",
        "rendered by ops/sign-release.sh from install/install.sh at release, with \
         the public key and the release location substituted in. A checkout has \
         the template, never the rendered copy",
    ),
];

fn shipping_paths() -> &'static std::collections::BTreeSet<String> {
    static TRACKED: std::sync::OnceLock<std::collections::BTreeSet<String>> =
        std::sync::OnceLock::new();
    TRACKED.get_or_init(|| shipping::paths().into_iter().collect())
}

fn normalize(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    Some(parts.join("/"))
}

fn documented_path_exists(token: &str) -> bool {
    let token = token.trim_end_matches('/');
    let tracked = shipping_paths();
    ["crates/resolute", "", "crates/resolute/src"]
        .iter()
        .filter_map(|root| {
            let joined = if root.is_empty() {
                token.to_string()
            } else {
                format!("{root}/{token}")
            };
            normalize(&joined)
        })
        .any(|candidate| {
            tracked.contains(&candidate)
                || tracked
                    .iter()
                    .any(|path| path.starts_with(&format!("{candidate}/")))
        })
}

fn missing_documented_paths(files: &[PathBuf]) -> Vec<String> {
    let mut missing = Vec::new();
    for (file, line, token) in documented_paths(files) {
        if PATHS_PRODUCED_NOT_COMMITTED
            .iter()
            .any(|(p, _)| *p == token)
        {
            continue;
        }
        if !documented_path_exists(&token) {
            missing.push(format!("{}:{line}  {token}", file.display()));
        }
    }
    missing
}

#[test]
fn generated_example_paths_are_real_outputs_and_an_invented_neighbor_is_not() {
    let fixture = Fixture::new("authored-example-paths");
    let plugin = fixture.cli(&["plugins", "new", "weather"]);
    assert!(plugin.ok, "{}", plugin.all());
    let skill = fixture.cli(&["skills", "new", "answer-check"]);
    assert!(skill.ok, "{}", skill.all());
    let paths = ["weather/resolute.toml", "weather/server.py", "weather/test_server.py", "weather/requirements.txt",
        "answer-check/resolute.toml", "answer-check/instructions.md", "answer-check/evals/first-case.toml"];
    let mut text = String::new();
    for path in paths {
        assert!(fixture.project().join(path).is_file(), "the scaffold did not create {path}");
        text.push_str(&format!("`{path}`\n"));
    }
    text.push_str("`weather/not-created.py`\n");
    let doc = fixture.project().join("authored-copy.md");
    std::fs::write(&doc, text).unwrap();
    let missing = missing_documented_paths(&[doc]);
    assert_eq!(missing.len(), 1, "{missing:?}");
    assert!(missing[0].ends_with("weather/not-created.py"));
}

#[test]
fn every_path_the_documentation_names_exists() {
    let surface = whole_surface();
    let found = documented_paths(&surface);
    assert!(
        found.len() >= 25,
        "only {} documented paths were found, which is too few for the \
         documentation set. The extractor has stopped reading something.",
        found.len()
    );

    let missing = missing_documented_paths(&surface);
    assert!(
        missing.is_empty(),
        "{} path(s) named in shipped documentation do not exist. Either the file \
         moved and the document did not, or the document names something that was \
         never built. If it is produced at release rather than committed, put it \
         on `PATHS_PRODUCED_NOT_COMMITTED` with the reason:\n  {}",
        missing.len(),
        missing.join("\n  ")
    );
}

#[test]
fn control_the_path_check_would_catch_a_moved_file() {
    let crate_root = Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf();
    let resolves = |token: &str| {
        [
            crate_root.join(token),
            repo_root().join(token),
            crate_root.join("src").join(token),
        ]
        .iter()
        .any(|c| c.exists())
    };

    for real in ["install/deps.sh", "ARCHITECTURE.md", "config/schema.rs"] {
        assert!(resolves(real), "{real} should resolve and does not");
    }
    for moved in [
        "install/deps-renamed.sh",
        "docs/a-document-nobody-wrote.md",
        "config/schema-moved.rs",
    ] {
        assert!(!resolves(moved), "{moved} should not resolve and does");
    }

    let found = documented_paths(&shipped_surface());
    assert!(
        found.iter().any(|(f, _, _)| f.ends_with("releasing.md")),
        "the path scan never read releasing.md"
    );
    assert!(
        found.iter().any(|(_, _, t)| t == "crates/resolute/install/install.sh"),
        "the path scan did not find crates/resolute/install/install.sh, which releasing.md names"
    );

    let doc = resolute::storage::scratch::root()
        .join(format!("resolute_path_control_{}.md", std::process::id()));
    std::fs::write(
        &doc,
        "Run `install/deps.sh` first.\n\
         Then see `install/deps-renamed.sh` for the rest.\n\
         The release writes `dist/latest.txt`, which is exempt.\n\
         A bare `turn.rs` is prose, not a path.\n",
    )
    .expect("the control must be able to write its own input");

    let missing = missing_documented_paths(std::slice::from_ref(&doc));
    let _ = std::fs::remove_file(&doc);

    assert_eq!(
        missing.len(),
        1,
        "the control document holds one moved path, one real path, one exempt \
         path and one bare filename. Exactly the moved one should be reported, \
         and {} were:\n  {}",
        missing.len(),
        missing.join("\n  ")
    );
    assert!(
        missing[0].contains("install/deps-renamed.sh"),
        "the wrong path was reported: {}",
        missing[0]
    );
}

fn scan_for_refused_hosts(files: &[PathBuf]) -> Vec<String> {
    let mut hits: Vec<String> = Vec::new();
    for path in files {
        let text = common::reads::must_read(path);
        for (index, line) in text.lines().enumerate() {
            for (name, why) in HOSTS_THAT_DO_NOT_EXIST {
                if names_refused_host(line, name) {
                    hits.push(format!(
                        "{}:{}  {name}  <- {why}",
                        path.display(),
                        index + 1
                    ));
                }
            }
        }
    }
    hits
}

#[test]
fn no_shipped_file_names_a_refused_host_anywhere() {
    let hits = scan_for_refused_hosts(&whole_surface());
    assert!(
        hits.is_empty(),
        "{} shipped line(s) name a host that does not exist. This check reads raw \
         text, so it does not matter whether it is a URL, an email, a comment or \
         prose — and a comment recording the defect counts, because a shipped \
         file quoting a dead address is how one spreads. The record belongs in \
         the commit message, not here:\n  {}",
        hits.len(),
        hits.join("\n  ")
    );
}

#[test]
fn control_the_raw_refusal_scan_would_catch_one() {
    assert!(
        !HOSTS_THAT_DO_NOT_EXIST.is_empty(),
        "an empty refusal list makes the scan above pass for ever"
    );

    let planted = [
        "curl -fsSL https://install.resolute.ai | sh",
        "Maintainer: Freedom LLM <hello@github.com/freedom-llm>",
        "# see the resolute.ai docs for details",
        "BASE=resolute.ai",
        "wget https://docs.resolute.ai/dependencies",
    ];
    let innocent = [
        "https://notresolute.ai/x",
        "https://github.com/BurntSushi/ripgrep",
        "resolute setup",
    ];

    let path = resolute::storage::scratch::root().join(format!(
        "resolute_refusal_control_{}.txt",
        std::process::id()
    ));
    let mut body = String::new();
    for line in planted.iter().chain(innocent.iter()) {
        body.push_str(line);
        body.push('\n');
    }
    std::fs::write(&path, &body).expect("the control must be able to write its own input");

    let hits = scan_for_refused_hosts(std::slice::from_ref(&path));
    let _ = std::fs::remove_file(&path);

    assert_eq!(
        hits.len(),
        planted.len(),
        "the scan found {} refused line(s) in a file holding {} planted and {} \
         innocent. Either it missed a shape or it fired on an innocent:\n  {}",
        hits.len(),
        planted.len(),
        innocent.len(),
        hits.join("\n  ")
    );
    for (offset, line) in planted.iter().enumerate() {
        let want = format!(":{}  ", offset + 1);
        assert!(
            hits.iter().any(|h| h.contains(&want)),
            "the scan did not report line {} ({line})",
            offset + 1
        );
    }
}

#[test]
fn control_the_stranger_walk_catches_each_shape_it_must() {
    let planted = [
        "curl https://a-host-nobody-recorded.dev/install | sh",
        "Mirror: another-unrecorded-host.com/downloads",
        "Maintainer: Somebody <ops@a-third-unrecorded-host.org>",
        "Download from https://an-unrecorded-host.sh/resolute",
    ];
    let innocent = [
        "Try https://example.com/thing or mail root@example.org",
        "Model: https://api.anthropic.com/v1/messages",
        "Local: http://localhost:8080 and http://127.0.0.1:9000",
        "Version 1.2.dev is not a host.",
    ];

    let path = resolute::storage::scratch::root().join(format!(
        "resolute_stranger_control_{}.md",
        std::process::id()
    ));
    let mut body = String::new();
    for line in planted.iter().chain(innocent.iter()) {
        body.push_str(line);
        body.push('\n');
    }
    std::fs::write(&path, &body).expect("the control must be able to write its own input");

    let found = scan_for_strangers(std::slice::from_ref(&path));
    let _ = std::fs::remove_file(&path);

    assert_eq!(
        found.len(),
        planted.len(),
        "the walk reported {} stranger(s) over {} planted and {} innocent lines. \
         Either a shape is invisible to it or it is firing on an example:\n  {}",
        found.len(),
        planted.len(),
        innocent.len(),
        found.join("\n  ")
    );
    for (offset, line) in planted.iter().enumerate() {
        let want = format!(":{}  ", offset + 1);
        assert!(
            found.iter().any(|f| f.contains(&want)),
            "the walk did not report line {} ({line})",
            offset + 1
        );
    }
}

#[test]
fn control_the_host_walk_would_catch_one() {
    assert!(
        !is_a_reserved_example("github.com/rust-lang/rust"),
        "the reserved-example test accepts a real host, so the gate above \
         cannot fail for any URL at all"
    );
    assert!(
        is_a_reserved_example("example.com"),
        "the reserved-example test rejects RFC 2606's own name, so every \
         legitimate placeholder in the tree would be reported"
    );
    assert!(
        is_a_reserved_example("mcp.example.com"),
        "a subdomain of a reserved name is still a placeholder"
    );
    assert!(
        !HOSTS_IN_USE.is_empty(),
        "the allowlist is empty, so it is not being consulted"
    );
}

fn config_keys_named_in_copy() -> Vec<(String, String)> {
    let mut files = Vec::new();
    rust_files(&src_root(), &mut files);
    files.sort();

    let mut found: Vec<(String, String)> = Vec::new();
    for path in &files {
        for (number, line) in logical_lines(path) {
            for piece in closed_backticked(&line) {
                let at = format!("{}:{}", path.display(), number);
                if let Some(rest) = piece.strip_prefix('[')
                    && let Some((section, tail)) = rest.split_once(']')
                    && section
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c == '_' || c == '.')
                    && !section.is_empty()
                {
                    let leaf = tail.trim();
                    if leaf.is_empty() {
                        found.push((section.to_string(), at));
                    } else if leaf.split_whitespace().count() == 1
                        && leaf.chars().all(|c| c.is_ascii_lowercase() || c == '_')
                    {
                        found.push((format!("{section}.{leaf}"), at));
                    }
                    continue;
                }
                let is_file_name = [
                    ".toml", ".md", ".json", ".jsonl", ".rs", ".log", ".sh", ".py", ".txt",
                ]
                .iter()
                .any(|ext| piece.ends_with(ext));
                let looks_dotted = piece.contains('.')
                    && !is_file_name
                    && !piece.contains(' ')
                    && !piece.contains('/')
                    && !piece.contains('(')
                    && piece
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c == '.' || c == '_')
                    && piece.split('.').all(|part| !part.is_empty());
                if looks_dotted {
                    found.push((piece.to_string(), at));
                }
            }
        }
    }
    found
}

#[test]
fn every_config_key_the_copy_names_is_one_the_loader_declares() {
    let named = config_keys_named_in_copy();
    assert!(
        named.len() > 40,
        "the scanner found {} config keys in the whole source tree, which means \
         it is not reading it",
        named.len()
    );

    let mut strangers: Vec<String> = Vec::new();
    for (key, at) in &named {
        if NOT_CONFIG_KEYS.iter().any(|(name, _)| name == key) {
            continue;
        }
        if resolute::config::schema::is_declared(key) {
            continue;
        }
        strangers.push(format!("{at}  {key}"));
    }
    assert!(
        strangers.is_empty(),
        "shipping copy names {} config keys the loader does not declare, so an \
         operator setting one would see no error and change nothing:\n{}",
        strangers.len(),
        strangers.join("\n")
    );
}

const NOT_CONFIG_KEYS: &[(&str, &str)] = &[
    (
        "terraform.tfstate",
        "the Terraform state filename the credential-file check recognizes, not a configuration key",
    ),
    (
        "mcp.tools_per_server",
        "a retired key: the copy names it only to say it is no longer read and how to remove it",
    ),
    (
        "access.projects",
        "a key in an agent's own resolute.toml, not config.toml",
    ),
    ("filesystem.temp", "a key in a tool's permission manifest"),
    ("permissions", "the table in a plugin's resolute.toml manifest, not config.toml"),
    (
        "exec.allowed_binaries",
        "a key in a tool's permission manifest",
    ),
    (
        "context.window",
        "a field in a model's manifest, not config.toml",
    ),
    ("classifier", "a section of a mode package, not config.toml"),
    (
        "contribution",
        "a section of a contribution declaration, not config.toml",
    ),
    ("prompt.update", "an MCP method name, not a config key"),
    ("prompt.get", "an MCP method name, not a config key"),
    ("prompt.list", "an MCP method name, not a config key"),
    ("prompt.delete", "an MCP method name, not a config key"),
    ("agent_email", "a table this version removed, named so an operator knows its keys are now inert"),
    ("session.list", "an MCP method name, not a config key"),
    ("chronicle.run", "an MCP method name, not a config key"),
    ("chronicle.steps", "a daemon message type, not a config key"),
    ("chronicle.event", "a daemon message type, not a config key"),
    ("session.events", "a daemon message type, not a config key"),
];

#[test]
fn control_an_undeclared_config_key_would_be_caught() {
    assert!(
        !resolute::config::schema::is_declared("model.no_such_key_anywhere"),
        "the oracle accepts a key that does not exist, so the gate cannot fail"
    );
    assert!(resolute::config::schema::is_declared("model.backend"));
}

#[test]
fn no_shipping_copy_has_a_gap_in_the_middle_of_a_sentence() {
    const ALLOWED: &[(&str, &str)] = &[
        (
            "cli/help_cmd.rs",
            "the usage block aligns flag descriptions into a column",
        ),
        (
            "skills/disclosure.rs",
            "the full-summary render indents `when to use` under its index line",
        ),
        (
            "tools/patch.rs",
            "example Rust source, where the indentation is the point",
        ),
    ];

    let mut offenders = Vec::new();
    let mut files = Vec::new();
    rust_files(&src_root(), &mut files);
    files.sort();
    for path in &files {
        let name = path
            .strip_prefix(src_root())
            .unwrap_or(path)
            .display()
            .to_string();
        if ALLOWED.iter().any(|(allowed, _)| name.starts_with(allowed)) {
            continue;
        }
        for (number, line) in shipping_lines(path) {
            for literal in string_literals(&line) {
                if let Some(at) = gap_in_a_sentence(&literal) {
                    offenders.push(format!(
                        "{name}:{number}: {:?}",
                        &literal[at.saturating_sub(30)..(at + 40).min(literal.len())]
                    ));
                }
            }
        }
    }

    assert!(
        files.len() > 50,
        "only {} source files were read, so this gate saw almost nothing",
        files.len()
    );
    assert!(
        offenders.is_empty(),
        "these strings reach an operator with a run of spaces in the middle of a \
         sentence, which is a source-line continuation showing through:\n{}",
        offenders.join("\n")
    );
}

fn string_literals(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes: Vec<char> = line.chars().collect();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != '"' {
            index += 1;
            continue;
        }
        let mut current = String::new();
        index += 1;
        while index < bytes.len() && bytes[index] != '"' {
            if bytes[index] == '\\' && index + 1 < bytes.len() {
                current.push(bytes[index]);
                index += 1;
            }
            current.push(bytes[index]);
            index += 1;
        }
        index += 1;
        out.push(current);
    }
    out
}

fn gap_in_a_sentence(text: &str) -> Option<usize> {
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] != ' ' {
            index += 1;
            continue;
        }
        let start = index;
        while index < chars.len() && chars[index] == ' ' {
            index += 1;
        }
        if index - start < 3 || start == 0 || index >= chars.len() {
            continue;
        }
        let before = chars[start - 1];
        let after = chars[index];
        if (before.is_ascii_lowercase() || before == ',' || before == '.')
            && (after.is_ascii_lowercase() || after == '`')
        {
            return Some(start);
        }
    }
    None
}

#[test]
fn control_the_gap_rule_catches_prose_and_leaves_alignment_alone() {
    assert!(gap_in_a_sentence("it has no directory    to delete.").is_some());
    assert!(gap_in_a_sentence("Keep decisions,      constraints").is_some());
    assert!(gap_in_a_sentence("the entry takes a name and       `budget`").is_some());
    assert!(gap_in_a_sentence("license:       AGPL-3.0").is_none());
    assert!(gap_in_a_sentence("[    ]").is_none());
    assert!(gap_in_a_sentence("  {:<24} {:<10}").is_none());
    assert!(gap_in_a_sentence("Cost   $0.04").is_none());
    assert!(gap_in_a_sentence("Done.  Next.").is_none());
    assert!(gap_in_a_sentence("No skill named `x` is installed.").is_none());
}

#[test]
fn control_the_invented_account_is_refused_and_cannot_be_allowlisted() {
    for named in [
        "github.com/freedom-llm",
        "github.com/freedom-llm/resolute",
        "github.com/freedom-llm/resolute/releasesx",
        "github.com/freedom-llm/resolute-skills",
        "github.com/freedom-llm/resolute-skills/releases",
        "resolute.ai",
        "install.resolute.ai",
        "install.resolute.ai/deps",
        "docs.resolute.ai/dependencies",
    ] {
        assert!(
            matches!(judge_host(named), Verdict::Refused(_)),
            "{named} is not refused: {:?}",
            judge_host(named)
        );
    }

    assert!(
        HOSTS_THAT_DO_NOT_EXIST
            .iter()
            .any(|(entry, _)| *entry == "github.com/freedom-llm"),
        "the refusal list no longer carries the account"
    );
    for forbidden in ["freedom-llm", "resolute.ai"] {
        assert!(
            !HOSTS_IN_USE
                .iter()
                .any(|(entry, _)| entry.contains(forbidden) && *entry != RELEASE_LOCATION),
            "`{forbidden}` is on the allowlist again"
        );
    }
    for released in [
        "github.com/freedom-llm/resolute/releases",
        "github.com/Freedom-LLM/Resolute/releases",
        "github.com/freedom-llm/resolute/releases/latest/download/install.sh",
        "github.com/freedom-llm/resolute/releases/download/v0.8.2/resolute-v0.8.2-x86_64-linux-musl",
    ] {
        assert!(
            matches!(judge_host(released), Verdict::Recorded(_)),
            "{released} is under the release location and is not recorded: {:?}",
            judge_host(released)
        );
    }
    assert!(
        !names_refused_host("curl ... https://github.com/Freedom-LLM/Resolute/releases/latest/download/install.sh | sh", "github.com/freedom-llm"),
        "the raw-text scan refuses the release location"
    );
    for guessed in [
        "https://github.com/Freedom-LLM/resolute-skills",
        "see github.com/freedom-llm for more",
        "${URL:-https://github.com/Freedom-LLM/Resolute}",
        "https://github.com/Freedom-LLM/Resolute/releasesx/latest",
    ] {
        assert!(
            names_refused_host(guessed, "github.com/freedom-llm"),
            "the raw-text scan lets a guessed address under the account through: {guessed}"
        );
    }

    assert!(matches!(
        judge_host("github.com/ggml-org/llama.cpp"),
        Verdict::Stranger
    ));
    for named in [
        "github.com/someone/a-plugin",
        "github.com/someone/a-plugin/releases/latest",
        "github.com/someone-else/a-tool",
    ] {
        assert!(
            matches!(judge_host(named), Verdict::Stranger),
            "{named} names a repository and is waved through: {:?}",
            judge_host(named)
        );
    }
    assert!(
        !matches!(
            judge_host("github.com/{owner}/{repo}/archive/refs/tags/{tag}.tar.gz"),
            Verdict::Recorded(_)
        ),
        "an archive under any repository is still recorded, and nothing fetches one"
    );
    assert!(matches!(
        judge_host("api.anthropic.com"),
        Verdict::Recorded(_)
    ));
    assert_eq!(judge_host("example.com"), Verdict::Example);
    assert_eq!(judge_host("no-such-host.invalid-tld"), Verdict::Stranger);
}

#[test]
fn no_shipped_copy_names_a_manifest_file_an_install_does_not_have() {
    let legacy = ["agent.toml", "mode.toml", "skill.toml"];
    let mut files = Vec::new();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    rust_files(&root.join("src"), &mut files);
    assert!(
        files.len() >= 200,
        "the walk came to {} source files, so it is reading nothing",
        files.len()
    );

    let mut offenders: Vec<String> = Vec::new();
    for path in &files {
        for (number, line) in shipping_lines(path) {

            if legacy.iter().any(|old| line.contains(old)) {
                offenders.push(format!(
                    "{}:{number}: {}",
                    path.strip_prefix(root).unwrap_or(path).display(),
                    line.trim()
                ));
            }
        }
    }

    assert!(
        offenders.is_empty(),
        "these shipped strings name a manifest file the product does not write, so \
         an operator who acts on the sentence looks for a file a current install \
         does not have. The name lives at `contribution::FILE`:\n  {}",
        offenders.join("\n  ")
    );
}

#[test]
fn a_host_this_project_records_is_one_its_copy_still_names() {
    let surface = whole_surface();
    let mut named: Vec<String> = Vec::new();
    for path in &surface {
        for (_, line) in doc_or_source_lines(path) {
            named.extend(bare_hosts_and_emails(path, &line));
            for scheme in ["http", "ws"] {
                let mut rest = line.as_str();
                while let Some(at) = rest.find(scheme) {
                    let after = &rest[at..];
                    let end = after
                        .find(|c: char| {
                            c.is_whitespace() || matches!(c, '"' | '`' | '<' | ')' | ',')
                        })
                        .unwrap_or(after.len());
                    named.push(after[..end].to_string());
                    rest = &after[end.max(1)..];
                }
            }
        }
    }
    assert!(
        named.len() > 50,
        "only {} host-shaped token(s) were read out of the surface, so this walk \
         proves nothing about the list",
        named.len()
    );

    let lowered: Vec<String> = named.iter().map(|held| held.to_lowercase()).collect();
    let mut excusing_nothing = Vec::new();
    for (entry, why) in HOSTS_IN_USE {
        let looked_for = entry.to_lowercase();
        if !lowered.iter().any(|held| held.contains(&looked_for)) {
            excusing_nothing.push(format!("{entry} - recorded because {why}"));
        }
    }
    assert!(
        excusing_nothing.is_empty(),
        "\n\nThese are recorded as places this project names and no shipping copy \
         names them. A row nothing matches is a standing permission for a host \
         nobody decided to name, so the next line of copy that names it passes \
         without anyone choosing that. Delete the row, or name the host:\n\n  {}\n",
        excusing_nothing.join("\n  ")
    );
}
