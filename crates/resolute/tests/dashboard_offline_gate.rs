#[path = "common/reads.rs"]
mod reads;

const NAMESPACE_PREFIXES: &[&str] = &["http://www.w3.org/"];

const NAMED_IN_A_MESSAGE: &[(&str, &str)] = &[(
    "https://t.me/",
    "the prefix a Telegram pairing link from the daemon must start with before the Settings card shows it \
     for the operator to open; the page compares a string and fetches nothing from it",
), (
    "https://react.dev/errors/",
    "the address the rendering library prints in its own error text so a reader can \
     decode a minified error number. It is a string in a message and nothing fetches \
     it. If this row stops matching the library has stopped printing it and the row \
     goes.",
)];

const REACHES_OUT_AT_LOAD: &[&str] = &["preconnect", "dns-prefetch", "prefetch", "preload"];

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn under(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<(String, String)>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            under(&path, root, out);
            continue;
        }
        let carries_text = path
            .extension()
            .and_then(|held| held.to_str())
            .is_some_and(|held| matches!(held, "ts" | "tsx" | "css" | "html" | "json"));
        if !carries_text {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .to_string();
        out.push((rel, reads::must_read(&path)));
    }
}

fn what_the_page_carries() -> Vec<(String, String)> {
    let root = repository_root();
    let mut out = Vec::new();
    under(&root.join("dashboard/src"), &root, &mut out);
    out.push((
        "dashboard/index.html".to_string(),
        reads::must_read(&root.join("dashboard/index.html")),
    ));
    for built in [
        "crates/resolute/assets/dashboard/index.html",
        "crates/resolute/assets/dashboard/assets/index.js",
        "crates/resolute/assets/dashboard/assets/index.css",
    ] {
        out.push((built.to_string(), reads::must_read(&root.join(built))));
    }
    assert!(
        out.len() > 20,
        "the walk read {} file(s), so an address the page reaches for would go unread",
        out.len()
    );
    out
}

fn addresses_in(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut at = 0usize;
    while at < bytes.len() {
        let rest = &text[at..];
        let Some(found) = rest.find("http") else {
            break;
        };
        let from = at + found;
        let tail = &text[from..];
        if !tail.starts_with("http://") && !tail.starts_with("https://") {
            at = from + 4;
            continue;
        }
        let end = tail
            .char_indices()
            .find(|(_, held)| {
                held.is_whitespace()
                    || matches!(
                        held,
                        '"' | '\'' | '`' | '<' | '>' | ')' | ']' | '}' | ',' | ';' | '\\'
                    )
            })
            .map(|(offset, _)| offset)
            .unwrap_or(tail.len());
        out.push(tail[..end].to_string());
        at = from + end.max(1);
    }
    out
}

fn reaches_off_this_machine(files: &[(String, String)]) -> Vec<String> {
    let mut out = Vec::new();
    for (rel, text) in files {
        for address in addresses_in(text) {
            if NAMESPACE_PREFIXES
                .iter()
                .any(|held| address.starts_with(held))
            {
                continue;
            }
            if NAMED_IN_A_MESSAGE
                .iter()
                .any(|(held, _)| address.starts_with(held))
            {
                continue;
            }
            out.push(format!("{rel}: {address}"));
        }
    }
    out
}

#[test]
fn the_page_reaches_nothing_but_the_daemon_that_served_it() {
    let found = reaches_off_this_machine(&what_the_page_carries());
    assert!(
        found.is_empty(),
        "the page carries an address off this machine, so opening it tells somebody \
         else that it was opened and makes the interface depend on their being up:\n  \
         {}",
        found.join("\n  ")
    );
}

#[test]
fn every_address_this_walk_excuses_is_one_the_page_still_carries() {
    let files = what_the_page_carries();
    for (address, why) in NAMED_IN_A_MESSAGE {
        assert!(
            files.iter().any(|(_, text)| text.contains(address)),
            "`{address}` is excused and the page no longer carries it, so the excuse \
             has outlived the thing it excused and goes. It was excused because {why}"
        );
    }
    for prefix in NAMESPACE_PREFIXES {
        assert!(
            files.iter().any(|(_, text)| text.contains(prefix)),
            "`{prefix}` is excused and the page no longer carries it"
        );
    }
}

fn rel_values(text: &str) -> Vec<String> {
    let lower = text.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut from = 0usize;
    while let Some(found) = lower[from..].find("rel=") {
        let at = from + found + "rel=".len();
        let tail = &text[at..];
        let (value, eaten) = match tail.chars().next() {
            Some(quote @ ('"' | '\'')) => {
                let inside = &tail[1..];
                match inside.find(quote) {
                    Some(end) => (inside[..end].to_string(), end + 2),
                    None => break,
                }
            }
            Some(_) => {
                let end = tail
                    .char_indices()
                    .find(|(_, held)| held.is_whitespace() || *held == '>' || *held == '/')
                    .map(|(offset, _)| offset)
                    .unwrap_or(tail.len());
                (tail[..end].to_string(), end)
            }
            None => break,
        };
        out.push(value);
        from = at + eaten.max(1);
    }
    out
}

fn opens_a_connection_at_load(files: &[(String, String)]) -> Vec<String> {
    let mut out = Vec::new();
    for (rel, text) in files {
        if !rel.ends_with(".html") {
            continue;
        }
        for value in rel_values(text) {
            for token in value.split_whitespace() {
                if REACHES_OUT_AT_LOAD
                    .iter()
                    .any(|held| token.eq_ignore_ascii_case(held))
                {
                    out.push(format!("{rel}: {token}"));
                }
            }
        }
    }
    out
}

#[test]
fn nothing_the_page_loads_asks_a_browser_to_open_a_connection_of_its_own() {
    let found = opens_a_connection_at_load(&what_the_page_carries());
    assert!(
        found.is_empty(),
        "the page asks a browser to open a connection before anything is rendered, \
         and the only server it may reach is the one that served it:\n  {}",
        found.join("\n  ")
    );
}

#[test]
fn control_the_walk_reads_a_link_however_its_relation_is_written() {
    for markup in [
        "<link rel=\"preconnect\" href=\"https://fonts.example\">",
        "<link rel='dns-prefetch' href='https://fonts.example'>",
        "<link rel=preconnect href=https://fonts.example>",
        "<link rel=\"preload stylesheet\" href=\"https://fonts.example\">",
        "<link REL=\"PRECONNECT\" href=\"https://fonts.example\">",
    ] {
        let planted = vec![("probe.html".to_string(), markup.to_string())];
        assert!(
            !opens_a_connection_at_load(&planted).is_empty(),
            "the walk reads `{markup}` as markup that opens no connection, so the \
             check above passes for that spelling"
        );
    }
    let ours = vec![(
        "probe.html".to_string(),
        "<link rel=\"icon\" href=\"/favicon.ico\">".to_string(),
    )];
    assert!(
        opens_a_connection_at_load(&ours).is_empty(),
        "a link that opens no connection is reported, so what this reports cannot be \
         acted on"
    );
    let elsewhere = vec![(
        "probe.tsx".to_string(),
        "const said = 'preconnect'".to_string(),
    )];
    assert!(
        opens_a_connection_at_load(&elsewhere).is_empty(),
        "a word in a script reads as markup a browser acts on"
    );
}

#[test]
fn control_the_walk_sees_an_address_off_this_machine_and_leaves_a_namespace_alone() {
    let planted = vec![(
        "probe.tsx".to_string(),
        "const FONT = 'https://fonts.example/inter.css'\n".to_string(),
    )];
    assert_eq!(
        reaches_off_this_machine(&planted),
        vec!["probe.tsx: https://fonts.example/inter.css".to_string()],
        "an address to somebody else's server reads as none at all, so the check \
         above passes for everything"
    );

    let namespace = vec![(
        "probe.tsx".to_string(),
        "<svg xmlns=\"http://www.w3.org/2000/svg\" />\n".to_string(),
    )];
    assert!(
        reaches_off_this_machine(&namespace).is_empty(),
        "an XML namespace, which names a vocabulary and is never fetched, reads as an \
         address the page reaches for, so what this reports cannot be acted on"
    );

    let ours = vec![(
        "probe.ts".to_string(),
        "await fetch('/api/call', { method: 'POST' })\n".to_string(),
    )];
    assert!(reaches_off_this_machine(&ours).is_empty());

    assert_eq!(
        addresses_in("see http://a.example/x, then https://b.example/y."),
        vec!["http://a.example/x", "https://b.example/y."],
        "the reader stops at the wrong character, so a second address on one line is \
         missed"
    );
}

fn front_end_files() -> Vec<(String, String)> {
    let root = repository_root().join("dashboard/src");
    let mut out = Vec::new();
    under(&root, &root, &mut out);
    out.retain(|(name, _)| name.ends_with(".ts") || name.ends_with(".tsx"));
    out
}

fn prose_literals(text: &str) -> Vec<String> {
    #[derive(PartialEq, Clone, Copy)]
    enum Held {
        Code,
        Single,
        Double,
        Template,
    }
    let mut out = Vec::new();
    let mut state = Held::Code;
    let mut open = String::new();
    let mut escaped = false;
    let held: Vec<char> = text.chars().collect();
    let mut at = 0;
    while at < held.len() {
        let c = held[at];
        match state {
            Held::Code => match c {
                '\'' => {
                    state = Held::Single;
                    open.clear();
                    escaped = false;
                }
                '"' => {
                    state = Held::Double;
                    open.clear();
                    escaped = false;
                }
                '`' => state = Held::Template,
                _ => {}
            },
            Held::Single | Held::Double => {
                let closes = if state == Held::Single { '\'' } else { '"' };
                if c == '\\' {
                    match held.get(at + 1) {
                        Some(&next @ ('\'' | '"' | '\\')) => open.push(next),
                        _ => escaped = true,
                    }
                    at += 2;
                    continue;
                }
                if c == closes {
                    if !escaped {
                        out.push(std::mem::take(&mut open));
                    }
                    open.clear();
                    state = Held::Code;
                } else if c == '\n' {
                    open.clear();
                    state = Held::Code;
                } else {
                    open.push(c);
                }
            }
            Held::Template => {
                if c == '\\' {
                    at += 2;
                    continue;
                }
                if c == '`' {
                    state = Held::Code;
                }
            }
        }
        at += 1;
    }
    out.retain(|one| {
        one.len() >= 14
            && one.len() <= 90
            && one.contains(' ')
            && one.trim() == one
            && !one.contains(['(', ')', '{', '}', '[', ']', '<', '>', ';', '=', '`', '$'])
            && one
                .split(|c: char| !c.is_ascii_alphabetic())
                .filter(|word| word.len() >= 2)
                .count()
                >= 3
    });
    out
}

#[test]
fn the_bundle_the_daemon_serves_carries_the_words_its_source_writes() {
    let bundle = reads::must_read(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/dashboard/assets/index.js"),
    );
    let files = front_end_files();
    assert!(
        files.len() >= 40,
        "the walk read {} front-end file(s), so a page that had stopped matching its \
         source would go unseen",
        files.len()
    );

    let mut collected = 0;
    let mut absent: Vec<String> = Vec::new();
    for (name, text) in &files {
        for held in prose_literals(text) {
            collected += 1;
            if !bundle.contains(&held) {
                absent.push(format!("{name}: {held}"));
            }
        }
    }
    assert!(
        collected >= 150,
        "the walk read {collected} sentence(s) out of the front end, which is too few \
         to stand for the page"
    );
    assert!(
        absent.is_empty(),
        "the built bundle an operator's browser receives does not carry these words, \
         so the page the daemon serves is not the page this repository holds. Run \
         crates/resolute/ops/build-dashboard.sh:\n  {}",
        absent.join("\n  ")
    );
}

#[test]
fn the_walk_reads_a_sentence_and_passes_over_the_code_beside_it() {
    let held = prose_literals(
        "const a = 'a sentence the page shows'\nconst b = 'x'\n\
         if (t.startsWith('a') || t.startsWith('b')) {}\n\
         const c = 'a second sentence it shows'\n",
    );
    assert!(
        held.contains(&"a sentence the page shows".to_string()),
        "the walk passed over a sentence: {held:?}"
    );
    assert!(
        !held.iter().any(|one| one.contains("startsWith")),
        "the walk read the code between two strings as a sentence: {held:?}"
    );

    let apostrophe = prose_literals(
        "const a = \"This removes the session's records from this machine\"\n\
         const b = 'a sentence after the apostrophe'\n",
    );
    assert_eq!(
        apostrophe,
        vec![
            "This removes the session's records from this machine".to_string(),
            "a sentence after the apostrophe".to_string()
        ],
        "an apostrophe inside a double-quoted sentence opened one the walk then read \
         across: {apostrophe:?}"
    );

    let escaped = prose_literals("const a = 'a table with a \\n row inside it'\n");
    assert!(
        escaped.is_empty(),
        "a sentence carrying an escape was read as the characters that spell it, \
         which the bundle never holds: {escaped:?}"
    );

    let quoted = prose_literals("const a = 'the word it\\'s written with'\n");
    assert_eq!(
        quoted,
        vec!["the word it's written with".to_string()],
        "an escaped apostrophe threw away the sentence around it: {quoted:?}"
    );
    assert!(
        held.contains(&"a second sentence it shows".to_string()),
        "the walk stopped reading at the code between two sentences: {held:?}"
    );
}
