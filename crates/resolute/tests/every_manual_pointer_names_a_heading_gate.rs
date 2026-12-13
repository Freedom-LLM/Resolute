#[path = "common/reads.rs"]
mod reads;
#[path = "common/source.rs"]
mod source;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn walk(path: &Path, files: &mut Vec<PathBuf>) {
    for entry in reads::absent_or_list(path) {
        let path = entry.path();
        if path.is_dir() { walk(&path, files); }
        else if path.extension().is_some_and(|ext| matches!(ext.to_str(), Some("rs" | "ts" | "tsx" | "js" | "sh"))) { files.push(path); }
    }
}

fn literals(text: &str) -> Vec<String> {
    literals_in(text, false)
}

fn literals_in(text: &str, other_quotes: bool) -> Vec<String> {
    let bytes = text.as_bytes();
    let continuation = regex::Regex::new(r"\\\n\s*").unwrap();
    let character = regex::Regex::new(r"^'(?:\\.|[^'\\\n])'").unwrap();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at..].starts_with(b"//") {
            at += text[at..].find('\n').unwrap_or(bytes.len() - at);
        } else if bytes[at..].starts_with(b"/*") {
            at += 2;
            let mut depth = 1;
            while at < bytes.len() && depth > 0 {
                if bytes[at..].starts_with(b"/*") { depth += 1; at += 2; }
                else if bytes[at..].starts_with(b"*/") { depth -= 1; at += 2; }
                else { at += 1; }
            }
        } else if bytes[at] == b'r' {
            let mut quote = at + 1;
            while bytes.get(quote) == Some(&b'#') { quote += 1; }
            if bytes.get(quote) == Some(&b'"') {
                let close = format!("\"{}", "#".repeat(quote - at - 1));
                let from = quote + 1;
                if let Some(end) = text[from..].find(&close) {
                    out.push(text[from..from + end].to_string());
                    at = from + end + close.len();
                } else { at = bytes.len(); }
            } else { at += 1; }
        } else if !other_quotes && bytes[at] == b'\'' {
            if let Some(found) = character.find(&text[at..]) { at += found.end(); }
            else { at += 1; }
        } else if bytes[at] == b'"' || other_quotes && matches!(bytes[at], b'\'' | b'\x60') {
            let quote = bytes[at];
            at += 1;
            let from = at;
            while at < bytes.len() && bytes[at] != quote {
                if bytes[at] == b'\\' { at += 1; }
                at += 1;
            }
            let end = at.min(bytes.len());
            out.push(continuation.replace_all(&text[from..end], "").replace("\\\"", "\"").replace("\\'", "'").replace("\\n", "\n"));
            at = (at + 1).min(bytes.len());
        } else { at += 1; }
    }
    out
}

fn string_constants(text: &str) -> BTreeMap<String, String> {
    let declaration = regex::Regex::new(r"\bconst\s+([A-Z][A-Z0-9_]*)\s*:\s*&(?:'static\s*)?str\s*=\s*([^;]+);").unwrap();
    declaration.captures_iter(text).filter_map(|found| {
        literals(&found[2]).into_iter().next().map(|value| (found[1].to_string(), value))
    }).collect()
}

fn expand_constants(text: &str, constants: &BTreeMap<String, String>) -> String {
    let field = regex::Regex::new(r"\{([A-Z][A-Z0-9_]*)\}").unwrap();
    field.replace_all(text, |found: &regex::Captures<'_>| {
        let matched = found.get(0).unwrap();
        let escaped = text.as_bytes().get(matched.start().wrapping_sub(1)) == Some(&b'{')
            || text.as_bytes().get(matched.end()) == Some(&b'}');
        if escaped { matched.as_str().to_string() }
        else { constants.get(&found[1]).cloned().unwrap_or_else(|| matched.as_str().to_string()) }
    }).into_owned()
}

fn module_of(path: &Path, root: &Path) -> Vec<String> {
    let relative = path.strip_prefix(root).unwrap();
    let mut parts: Vec<_> = relative.with_extension("").components().map(|part| part.as_os_str().to_string_lossy().into_owned()).collect();
    if parts.last().is_some_and(|part| matches!(part.as_str(), "mod" | "lib" | "main")) { parts.pop(); }
    parts
}

fn constant_path(parts: &[String], module: &[String]) -> String {
    let mut base = module.to_vec();
    let mut at = 0;
    match parts.first().map(String::as_str) {
        Some("crate" | "resolute") => { base.clear(); at = 1; }
        Some("self") => at = 1,
        _ => {}
    }
    while parts.get(at).is_some_and(|part| part == "super") { base.pop(); at += 1; }
    base.extend_from_slice(&parts[at..]);
    base.join("::")
}

fn test_only(attributes: &[syn::Attribute]) -> bool {
    attributes.iter().any(|attribute| match &attribute.meta {
        syn::Meta::List(list) if list.path.is_ident("cfg") => list.tokens.to_string() == "test",
        _ => false,
    })
}

fn imported_constants(text: &str, module: &[String], all: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    fn imports(tree: &syn::UseTree, prefix: &[String], out: &mut Vec<(Vec<String>, String)>) {
        match tree {
            syn::UseTree::Path(path) => { let mut next = prefix.to_vec(); next.push(path.ident.to_string()); imports(&path.tree, &next, out); }
            syn::UseTree::Name(name) => { let mut path = prefix.to_vec(); path.push(name.ident.to_string()); out.push((path, name.ident.to_string())); }
            syn::UseTree::Rename(name) => { let mut path = prefix.to_vec(); path.push(name.ident.to_string()); out.push((path, name.rename.to_string())); }
            syn::UseTree::Group(group) => for item in &group.items { imports(item, prefix, out); },
            _ => {}
        }
    }
    struct Uses(Vec<(Vec<String>, String)>);
    impl<'ast> syn::visit::Visit<'ast> for Uses {
        fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) { if !test_only(&item.attrs) { syn::visit::visit_item_mod(self, item); } }
        fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) { if !test_only(&item.attrs) { syn::visit::visit_item_fn(self, item); } }

        fn visit_item_use(&mut self, item: &'ast syn::ItemUse) { imports(&item.tree, &[], &mut self.0); }
    }
    let parsed = syn::parse_file(text).unwrap();
    let mut uses = Uses(Vec::new());
    syn::visit::Visit::visit_file(&mut uses, &parsed);
    let mut constants = string_constants(&source::strip_test_blocks(text));
    for (path, alias) in uses.0 {
        if let Some(value) = all.get(&constant_path(&path, module)) { constants.insert(alias, value.clone()); }
    }
    constants
}

fn formatted_literals(text: &str, module: &[String], all: &BTreeMap<String, String>, local: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    use syn::parse::Parser;
    struct Formats<'a> { module: &'a [String], all: &'a BTreeMap<String, String>, local: &'a BTreeMap<String, String>, found: BTreeMap<String, String> }
    impl<'ast> syn::visit::Visit<'ast> for Formats<'_> {
        fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) { if !test_only(&item.attrs) { syn::visit::visit_item_mod(self, item); } }
        fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) { if !test_only(&item.attrs) { syn::visit::visit_item_fn(self, item); } }

        fn visit_macro(&mut self, node: &'ast syn::Macro) {
            let accepted = node.path.segments.last().is_some_and(|part| matches!(part.ident.to_string().as_str(), "format" | "format_args" | "write" | "writeln" | "print" | "println" | "eprint" | "eprintln"));
            if accepted && let Ok(args) = syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated.parse2(node.tokens.clone()) {
                let args: Vec<_> = args.iter().collect();
                if let Some((at, literal)) = args.iter().enumerate().find_map(|(at, expr)| match expr {
                    syn::Expr::Lit(value) => match &value.lit { syn::Lit::Str(text) => Some((at, text.value())), _ => None },
                    _ => None,
                }) {
                    let expanded = expand_constants(&literal, self.local);
                    if has_pointer(&expanded) {
                        let slots = regex::Regex::new(r"\{([0-9]*)(?::[^{}]*)?\}").unwrap();
                        let mut sequential = 0;
                        let resolved = slots.replace_all(&expanded, |found: &regex::Captures<'_>| {
                            let whole = found.get(0).unwrap();
                            if expanded.as_bytes().get(whole.start().wrapping_sub(1)) == Some(&b'{') || expanded.as_bytes().get(whole.end()) == Some(&b'}') { return whole.as_str().to_string(); }
                            let position = if found[1].is_empty() { let next = sequential; sequential += 1; next } else { found[1].parse().unwrap() };
                            let Some(syn::Expr::Path(path)) = args.get(at + 1 + position).copied() else { return whole.as_str().to_string(); };
                            let parts: Vec<_> = path.path.segments.iter().map(|part| part.ident.to_string()).collect();
                            let value = if parts.len() == 1 { self.local.get(&parts[0]) } else { self.all.get(&constant_path(&parts, self.module)) };
                            value.cloned().unwrap_or_else(|| whole.as_str().to_string())
                        }).into_owned();
                        self.found.insert(literal, resolved);
                    }
                }
            }
            syn::visit::visit_macro(self, node);
        }
    }
    let parsed = syn::parse_file(text).unwrap();
    let mut formats = Formats { module, all, local, found: BTreeMap::new() };
    syn::visit::Visit::visit_file(&mut formats, &parsed);
    formats.found
}

fn headings(manual: &str) -> BTreeSet<&str> {
    let mut fenced = false;
    manual.lines().filter_map(|line| {
        if line.starts_with("```") { fenced = !fenced; return None; }
        if fenced { return None; }
        let title = line.trim_start_matches('#');
        (title.len() != line.len() && title.starts_with(' ')).then(|| title.trim())
    }).collect()
}

fn check(text: &str, headings: &BTreeSet<&str>) -> Result<usize, String> {
    destinations_of(text, headings).map(|titles| titles.len())
}

fn destinations_of(text: &str, headings: &BTreeSet<&str>) -> Result<Vec<String>, String> {
    let start = regex::Regex::new(r"(?i)the (?:operator's )?manual explains|the manual says (?:more|how)").unwrap();
    let pointer = regex::Regex::new(r#"(?is)^(?:the (?:operator's )?manual explains .+?|the manual says (?:more|how)) under "([^"]+)"(?:\.|$)"#).unwrap();
    let short_form = regex::Regex::new(r"(?i)Manual: ([^.\n]+?)(?: explains|[.\n]|$)").unwrap();
    let nested = regex::Regex::new(r"(?i)operator's manual, ([^.\n]+)(?:[.\n]|$)").unwrap();
    let punctuation = regex::Regex::new(r"(?i)[a-z0-9)] the manual explains|\.\)\. the manual").unwrap();
    if start.find_iter(text).count() > 1 { return Err(format!("repeated procedure in one message: {text}")); }
    if punctuation.is_match(text) { return Err(format!("procedure lacks a full stop or doubles punctuation: {text}")); }
    let mut found_titles = Vec::new();
    for found in start.find_iter(text) {
        let found = pointer.captures(&text[found.start()..]).ok_or_else(|| format!("incomplete manual pointer: {text}"))?;
        let title = found.get(1).unwrap().as_str();
        if !headings.contains(title) { return Err(format!("manual heading does not exist exactly: {title}")); }
        found_titles.push(title.to_string());
    }
    let package = regex::Regex::new(r#"(?i)the operator's manual says how to go on in "([^"]+)", under "([^"]+)""#).unwrap();
    for found in package.captures_iter(text) {
        for index in [1, 2] {
            let title = found.get(index).unwrap().as_str();
            if !headings.contains(title) { return Err(format!("manual heading does not exist exactly: {title}")); }
            found_titles.push(title.to_string());
        }
    }
    for expression in [r#"(?i)see the manual section ([A-Za-z][^.\n]*)(?:\.|$)"#, r#"(?i)see the manual section "([^"]+)""#, r#"(?i)see "([^"]+)" in the manual"#] {
        let pattern = regex::Regex::new(expression).unwrap();
        for found in pattern.captures_iter(text) {
            let title = found.get(1).unwrap().as_str();
            if !headings.contains(title) { return Err(format!("manual heading does not exist exactly: {title}")); }
            found_titles.push(title.to_string());
        }
    }
    for found in short_form.captures_iter(text) {
        let title = found.get(1).unwrap().as_str();
        if !headings.contains(title) { return Err(format!("manual heading does not exist exactly: {title}")); }
        found_titles.push(title.to_string());
    }
    for found in nested.captures_iter(text) {
        for title in found[1].split(',').map(str::trim) {
            if !headings.contains(title) { return Err(format!("manual heading does not exist exactly: {title}")); }
            found_titles.push(title.to_string());
        }
    }
    Ok(found_titles)
}

fn says_a_repair(section: &str) -> Result<(), String> {
    let named = regex::Regex::new(r"`[^`\n]+`").unwrap();
    let mut fenced = false;
    let prose: Vec<&str> = section.lines().skip(1).filter(|line| {
        if line.starts_with("```") { fenced = !fenced; return false; }
        !fenced && !line.starts_with('#')
    }).collect();
    let prose = prose.join("\n");
    if prose.trim().is_empty() {
        return Err("the section a refusal sends the reader to is empty".to_string());
    }
    let characters: Vec<(usize, char)> = prose.char_indices().collect();
    let mut sentences = Vec::new();
    let mut from = 0;
    for (index, &(at, character)) in characters.iter().enumerate() {
        let ends = ['.', '!', '?'].contains(&character) && characters.get(index + 1).is_none_or(|(_, next)| next.is_whitespace());
        if ends {
            sentences.push(&prose[from..at + 1]);
            from = at + 1;
        }
    }
    let sentence = sentences.into_iter().find(|sentence| named.is_match(sentence));
    match sentence {
        Some(_) => Ok(()),
        None => Err("the section a refusal sends the reader to has no sentence naming a command or setting in backticks, so it does not say the repair".to_string()),
    }
}

fn has_pointer(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.split(|character: char| !character.is_ascii_alphabetic()).any(|word| word == "manual")
}

#[test]
fn every_product_manual_pointer_names_an_existing_heading() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let manual = reads::must_read(&root.join("docs/manual.md"));
    let headings = headings(&manual);
    let repository = root.parent().and_then(Path::parent).unwrap();
    let mut files = Vec::new();
    for directory in [root.join("src"), repository.join("dashboard/src"), root.join("ops")] { walk(&directory, &mut files); }
    let source_root = root.join("src");
    let mut all = BTreeMap::new();
    for path in files.iter().filter(|path| path.starts_with(&source_root)) {
        let text = source::strip_test_blocks(&reads::must_read(path));
        let module = module_of(path, &source_root);
        for (name, value) in string_constants(&text) {
            let mut parts = module.clone(); parts.push(name); all.insert(parts.join("::"), value);
        }
    }
    let api = reads::must_read(&root.join("docs/api.md"));
    let api_names: BTreeSet<_> = api.lines().filter_map(|line| line.strip_prefix("| `").and_then(|tail| tail.split_once('`')).map(|(name, _)| name.to_string())).collect();
    let mut count = 0;
    let mut failures = Vec::new();
    let mut destinations = BTreeSet::new();
    for path in &files {
        let raw = reads::must_read(path);
        let text = raw.clone();
        let text = if path.extension().is_some_and(|ext| ext == "rs") { source::strip_test_blocks(&text) } else { text };
        let rust = path.extension().is_some_and(|ext| ext == "rs") && path.starts_with(&source_root);
        let module = if rust { module_of(path, &source_root) } else { Vec::new() };
        let constants = if rust { imported_constants(&raw, &module, &all) } else { string_constants(&text) };
        let formats = if rust { formatted_literals(&raw, &module, &all, &constants) } else { BTreeMap::new() };
        let pointer_fields = constants.iter().filter(|(_, value)| has_pointer(value))
            .map(|(name, _)| format!("{{{name}}}")).collect::<Vec<_>>();
        let other_quotes = path.extension().is_none_or(|ext| ext != "rs");
        for literal in literals_in(&text, other_quotes) {
            let methods: Vec<_> = api_names.iter().filter(|name| (name.contains('.') || name.contains('/')) && literal.contains(name.as_str())).cloned().collect();
            if !methods.is_empty() && literal.chars().any(char::is_whitespace) {
                eprintln!("api-reference {}", serde_json::json!({"file": path.strip_prefix(repository).unwrap().display().to_string(), "literal": literal, "methods": methods}));
            }
            if !has_pointer(&literal) && !pointer_fields.iter().any(|field| literal.contains(field)) { continue; }
            let expanded = formats.get(&literal).cloned().unwrap_or_else(|| expand_constants(&literal, &constants));
            eprintln!("manual-reference {}", serde_json::json!({"file": path.strip_prefix(repository).unwrap().display().to_string(), "literal": expanded, "source": literal}));
            match destinations_of(&expanded, &headings) {
                Ok(found) => {
                    count += found.len();
                    destinations.extend(found);
                }
                Err(why) => failures.push(format!("{}: {why}", path.strip_prefix(repository).unwrap().display())),
            }
        }
    }
    for title in &destinations {
        if let Err(why) = says_a_repair(section(&manual, title)) {
            failures.push(format!("docs/manual.md \"{title}\": {why}"));
        }
    }
    eprintln!("Read {} product files, checked {count} manual pointers and the content of {} destination sections", files.len(), destinations.len());
    assert!(count > 0, "no product manual pointer was measured");
    assert!(destinations.len() > 10, "only {} destination sections were read, so the content check measured almost nothing", destinations.len());
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_misspelled_pointer_is_refused_and_an_exact_one_passes() {
    let headings = headings("## Repairing a held call\n");
    assert!(check("The manual explains repair under \"Repairing a held call\".", &headings).is_ok());
    assert!(check("The manual explains repair under \"Repairing a held cal\".", &headings).is_err());
    assert!(check("The manual explains repair without a title.", &headings).is_err());
}

#[test]
fn the_refusal_families_carry_their_manual_procedure() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let rows = [
        ("storage/obstacle.rs", "could not be used", "When a shared file cannot be written"),
        ("main.rs", "The manual explains update repair", "When a signed release cannot be installed"),
        ("daemon/updates.rs", "Automatic update failed:", "When a signed release cannot be installed"),
        ("tools/budget.rs", "call budget is spent", "Tool call budgets"),
        ("tools/budget.rs", "turn's tool budget is spent", "Tool call budgets"),
        ("tools/budget.rs", "forbidden by `disallowed_tools`", "When tool policy refuses a call"),
        ("agents/admission.rs", "agent is over the cost limit", "When a session or worker cannot start"),
        ("agents/access.rs", "cost limit, so the wake was not acted on", "When a session or worker cannot start"),
        ("agents/access.rs", "has spent cannot be read", "When a session or worker cannot start"),
        ("tools/schedule.rs", "Schedule: `action` is required", "When a calendar change is refused"),
        ("tools/schedule.rs", "Schedule: {}", "When a calendar change is refused"),
        ("sandbox/run.rs", "Tool launch refused:", "Enabling unprivileged user namespaces"),
        ("security/bridge.rs", "Refused at the egress bridge: {why}", "When network access is refused"),
        ("security/bridge.rs", "is not in the egress allowlist", "When network access is refused"),
        ("daemon/levels.rs", "The operator must unlock an approved dashboard", "When a device needs a higher level"),
        ("daemon/levels.rs", "This connection is not authorized", "When a device needs a higher level"),
        ("daemon/credentials.rs", "Sign-in is locked", "When the user password is held"),
        ("storage/atomic.rs", "byte limit for a record file", "When a record file exceeds 1 GiB"),
        ("cli/agent.rs", "The daemon running now reads", "When the daemon reads another configuration"),
        ("sandbox/netns.rs", "Cannot create the session network namespace", "Enabling unprivileged user namespaces"),
        ("plugin/install.rs", "Confined installation is unavailable", "Enabling unprivileged user namespaces"),
        ("security/door_server.rs", "the egress door was handed an allowlist", "When network access is refused"),
        ("security/injection.rs", "Refused: this command would reach", "When network access is refused"),
        ("tools/web.rs", "web: {host}:{port} refused", "When network access is refused"),
        ("sandbox/manifest.rs", "Refused: `{binary}`", "When an input or reply fails validation"),
        ("sandbox/grants.rs", "The operator denied this call", "When a permission decision stops a call"),
        ("sandbox/catastrophic.rs", "This command is refused outright", "When a command is refused outright"),
        ("sandbox/cgroup.rs", "refusing to start the tool unconfined", "When a tool launch is refused by the host"),
        ("sandbox/kill.rs", "Tool launch refused: child adoption", "When a tool launch is refused by the host"),
        ("sandbox/redaction.rs", "Redaction failure: secret detected", "When a credential would be exposed"),
    ];
    let mut missing = Vec::new();
    for (file, message, title) in rows {
        let text = source::strip_test_blocks(&reads::must_read(&root.join(file)));
        let found = literals(&text).iter().any(|literal| literal.contains(message) && has_pointer(literal) && (literal.contains(&format!("under \"{title}\".")) || literal.contains(&format!("Manual: {title}."))));
        eprintln!("{} {file}: {message}", if found { "GREEN" } else { "RED" });
        if !found { missing.push(format!("{file}: {message} lacks {title}")); }
    }
    assert!(missing.is_empty(), "{}", missing.join("\n"));
}

#[test]
fn pointers_survive_raw_and_page_string_spellings() {
    let pointer = "The manual explains repair under \"Repairing a held call\".";
    let hashes = "#".repeat(40);
    assert_eq!(literals(&format!("r{hashes}\"{pointer}\"{hashes}")), vec![pointer]);
    for quote in ['\'', '\x60'] {
        assert_eq!(literals_in(&format!("{quote}{pointer}{quote}"), true), vec![pointer]);
    }
    assert!(literals("/* outer /* \"not a product string\" */ still a comment */").is_empty());
}

#[test]
fn a_constant_heading_is_checked_after_its_format_field_is_resolved() {
    let constants = string_constants(r#"const SECTION: &str = "\"Repairing a held call\"";"#);
    let headings = headings("## Repairing a held call\n");
    let pointer = "The manual explains repair under {SECTION}.";
    assert!(check(&expand_constants(pointer, &constants), &headings).is_ok());
    let wrong = string_constants(r#"const SECTION: &str = "\"Repairing a held cal\"";"#);
    assert!(check(&expand_constants(pointer, &wrong), &headings).is_err());
    assert!(check(&expand_constants("The manual explains repair under {{SECTION}}.", &constants), &headings).is_err());
}

fn one_procedure(message: &str) {
    assert_eq!(message.to_lowercase().matches("the manual explains").count(), 1, "a composed message must carry one procedure: {message}");
    assert!(!message.contains(".."), "doubled punctuation: {message}");
}

#[test]
fn an_update_failure_reaches_a_page_with_one_procedure() {
    let home = resolute::storage::scratch::root().join(format!("update-procedure-{}", resolute::session::live::new_id()));
    std::fs::create_dir_all(&home).unwrap();
    let why = resolute::update::space::require_update_room(&home.join("absent"), 0, 0, None).unwrap_err();
    resolute::daemon::updates::record_outcome(&home, false, &format!("Version 999.0.0 was not installed: {why}")).unwrap();
    std::fs::write(home.join("config.toml"), "[update]\nmode='automatic'\n").unwrap();
    let config = resolute::config::load_for_the_daemon(&home).unwrap();
    let status = resolute::daemon::updates::update_status(&home, Some(&config));
    std::fs::remove_dir_all(&home).unwrap();
    one_procedure(status["notice"].as_str().unwrap());
}

#[test]
fn a_calendar_storage_failure_reaches_the_tool_with_one_procedure() {
    let home = resolute::storage::scratch::root().join(format!("calendar-procedure-{}", resolute::session::live::new_id()));
    std::fs::create_dir_all(&home).unwrap();
    let args = serde_json::json!({"action":"get","id":-1}).as_object().unwrap().clone();
    let message = resolute::tools::schedule::keep_the_calendar(&home, &args).unwrap_err();
    std::fs::remove_dir_all(&home).unwrap();
    one_procedure(&message);
}

#[test]
fn namespace_fragments_do_not_put_a_procedure_inside_a_sentence() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let source = reads::must_read(&root.join("src/sandbox/spawn.rs"));
    let body = source.split("pub fn unavailable_reason()").nth(1).unwrap().split("struct Plan").next().unwrap();
    assert!(!body.contains("The manual explains"), "a namespace fragment carries a procedure");
    if let Some(message) = resolute::plugin::install::confinement_unavailable_reason() {
        one_procedure(&message);
    }
}

#[test]
fn pointer_spellings_and_punctuation_are_checked() {
    let headings = headings("## Repairing a held call\n## Configuration\n## Keeping it healthy\n### Tool recovery\n");
    for message in ["the manual explains repair under \"Repairing a held call\".", "Manual: Configuration.", "Manual: Configuration explains the setting.", "See the operator's manual, Keeping it healthy, Tool recovery."] {
        assert!(check(message, &headings).is_ok(), "{message}");
    }
    for message in ["Manual: Configuraton.", "See the operator's manual, Keeping it healthy, Tool recovry.", "repair The manual explains repair under \"Repairing a held call\".", "repair.). The manual explains repair under \"Repairing a held call\".", "The manual explains repair under \"Configuration\". The manual explains repair under \"Configuration\"."] {
        assert!(check(message, &headings).is_err(), "{message}");
    }
}

#[test]
fn an_outright_refusal_has_an_owner_only_procedure() {
    let message = resolute::sandbox::catastrophic::HARD_BLOCK_TO_THE_AGENT;
    assert!(message.contains("When a command is refused outright"));
    assert!(!message.contains("Rebel"));
    assert!(resolute::sandbox::catastrophic::hard_blocked_message("reboot", "reboot").contains("The seven hard blocks, and what Rebel Mode may do about them"));
}

#[test]
fn a_web_refusal_keeps_the_egress_reason_and_one_procedure() {
    let home = resolute::storage::scratch::root().join(format!("web-procedure-{}", resolute::session::live::new_id()));
    std::fs::create_dir_all(&home).unwrap();
    let args = serde_json::json!({"url":"https://example.invalid/"}).as_object().unwrap().clone();
    let allowed = resolute::security::egress::Allowlist::parse(&["allowed.invalid:443".to_string()]).unwrap();
    let message = resolute::tools::web::fetch_under(&args, &home, Some(&allowed)).unwrap_err();
    std::fs::remove_dir_all(home).unwrap();
    assert!(message.contains("not in the egress allowlist"), "{message}");
    one_procedure(&message);
}

#[test]
fn alternate_manual_pointer_forms_cannot_name_a_missing_heading() {
    let headings = headings("## Repairing a held call\n");
    for message in [
        "See the manual section Repairing a held cal.",
        "See the manual section \"Repairing a held cal\".",
        "See \"Repairing a held cal\" in the manual.",
        "The manual says more under \"Repairing a held cal\".",
        "The operator's manual explains the procedure under \"Repairing a held cal\".",
    ] {
        assert!(check(message, &headings).is_err(), "a missing heading passed in this pointer form: {message}");
    }
    for message in [
        "See the manual section Repairing a held call.",
        "See the manual section \"Repairing a held call\".",
        "See \"Repairing a held call\" in the manual.",
        "The manual says more under \"Repairing a held call\".",
        "The operator's manual explains the procedure under \"Repairing a held call\".",
    ] {
        assert_eq!(check(message, &headings).unwrap(), 1, "the valid pointer was not measured: {message}");
    }
}

fn section<'a>(manual: &'a str, title: &str) -> &'a str {
    let lines: Vec<_> = manual.split_inclusive('\n').collect();
    let mut fenced = false;
    let titles: Vec<_> = lines.iter().enumerate().filter_map(|(index, line)| {
        if line.starts_with("```") { fenced = !fenced; return None; }
        if fenced { return None; }
        let depth = line.chars().take_while(|character| *character == '#').count();
        (depth > 0 && line.as_bytes().get(depth) == Some(&b' ')).then(|| (index, depth, line[depth..].trim()))
    }).collect();
    let &(at, depth, _) = titles.iter().find(|(_, _, found)| *found == title).unwrap_or_else(|| panic!("manual section absent: {title}"));
    let end = titles.iter().find(|(index, level, _)| *index > at && *level <= depth).map(|(index, _, _)| *index).unwrap_or(lines.len());
    let start_bytes: usize = lines[..at].iter().map(|line| line.len()).sum();
    let end_bytes: usize = lines[..end].iter().map(|line| line.len()).sum();
    &manual[start_bytes..end_bytes]
}

#[test]
fn a_destination_section_emptied_of_its_repair_is_refused_and_a_whole_one_passes() {
    let manual = "## When a thing is refused\n\nThe owner raises the cap with `resolute config set thing.cap 5` and retries.\n\n## When a thing is held\n\n## When a thing is only described\n\nThe owner waits and tries again.\n\n## When a thing is fenced\n\n```\n`resolute fenced`.\n```\n";
    assert_eq!(says_a_repair(section(manual, "When a thing is refused")), Ok(()), "the control failed: a section naming its command was refused");
    let emptied = says_a_repair(section(manual, "When a thing is held"));
    assert!(emptied.as_ref().is_err_and(|why| why.contains("empty")), "an emptied destination section passed: {emptied:?}");
    for title in ["When a thing is only described", "When a thing is fenced"] {
        assert!(says_a_repair(section(manual, title)).is_err(), "a destination section with no sentence naming a command or setting passed: {title}");
    }
}

#[test]
fn the_path_refusal_destination_explains_each_host_repair_it_is_sent() {
    let manual = reads::must_read(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("docs/manual.md"));
    let repair = section(&manual, "When a file or project path is refused");
    for step in ["TMPDIR", "writable cgroup mounts", "NUL", "without `..`", "working directory", "resolute config check"] {
        assert!(repair.contains(step), "the existing path-refusal section omits this named repair: {step}");
    }
}

#[test]
fn the_budget_refusal_destination_distinguishes_the_two_repairs() {
    let manual = reads::must_read(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("docs/manual.md"));
    let repair = section(&manual, "Tool call budgets");
    for step in ["End the turn", "next turn starts a fresh", "operator", "another tool", "tool_budgets"] {
        assert!(repair.contains(step), "the budget-refusal section omits this named repair: {step}");
    }
}

#[test]
fn imported_and_positional_headings_are_resolved_before_they_are_checked() {
    let all = BTreeMap::from([
        ("transport::MANUAL".to_string(), "See the manual section \"Repairing a held cal\".".to_string()),
        ("fit::SECTION".to_string(), "\"Repairing a held call\"".to_string()),
    ]);
    let module = vec!["client".to_string()];
    let text = r#"
        use super::transport::MANUAL as REPAIR;
        fn refusal() { format!("Cannot connect. {REPAIR}"); }
        fn fit() { format!("The operator's manual explains the procedure under {}.", super::fit::SECTION); }
        #[cfg(test)] mod tests { fn unused() { format!("The operator's manual explains the procedure under {}.", super::wrong::SECTION); } }
    "#;
    let local = imported_constants(text, &module, &all);
    let found = formatted_literals(text, &module, &all, &local);
    let titles = headings("## Repairing a held call\n");
    assert!(check(found.get("Cannot connect. {REPAIR}").unwrap(), &titles).is_err());
    let fitted = found.get("The operator's manual explains the procedure under {}.").unwrap();
    assert_eq!(check(fitted, &titles).unwrap(), 1);
    assert_eq!(found.len(), 2, "a test-only macro changed production pointer resolution");
    assert_eq!(constant_path(&["crate".into(), "fit".into(), "SECTION".into()], &module), "fit::SECTION");
    assert_eq!(constant_path(&["self".into(), "SECTION".into()], &module), "client::SECTION");
}

#[test]
fn a_section_title_without_its_repair_does_not_satisfy_the_destination_check() {
    let manual = "## First\nrepair here\n### Nested\ninside\n## Second\nother repair\n";
    let first = section(manual, "First");
    assert!(first.contains("repair here") && first.contains("inside"));
    assert!(!first.contains("other repair"));
    assert!(!section("## First\n", "First").contains("repair here"));
    let fenced = "## First\n```text\n## Second\n```\nrepair here\n## Second\nother repair\n";
    assert!(section(fenced, "First").contains("repair here"));
}

#[test]
fn peer_tool_listing_refusals_land_on_the_peer_reply_contract() {
    let api = reads::must_read(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("docs/api.md"));
    let peer = section(&api, "4. The plugin host protocol");
    for step in ["`tools` array", "`nextCursor`", "server author", "resolute mcp reconnect"] {
        assert!(peer.contains(step), "the peer-list refusal has no repair in the plugin API section: {step}");
    }
    let source = reads::must_read(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/mcp/limits.rs"));
    let bound = regex::Regex::new(r"const TOOL_LIST_PAGES_AT_MOST: usize = ([0-9]+);").unwrap();
    let pages = bound.captures(&source).expect("the peer-list page bound is declared");
    assert!(peer.contains(&format!("{} pages", &pages[1])), "the peer-list documentation does not use the host's page bound");
}
