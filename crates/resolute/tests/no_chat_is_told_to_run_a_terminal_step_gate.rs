#[path = "common/source.rs"]
mod source;

use resolute::agents::chat_words::{self, a_terminal_step_in, an_operator_step_in, for_the_chat};
use resolute::agents::connector;
use std::path::Path;

const CHAT_FUNCTIONS: [(&str, &str); 33] = [
    ("daemon/platforms.rs", "answer"),
    ("daemon/platforms.rs", "resume_for"),
    ("daemon/platforms.rs", "a_new_conversation"),
    ("daemon/platforms.rs", "started_a_new_conversation"),
    ("daemon/platforms.rs", "for_the_own_agent"),
    ("daemon/platforms.rs", "say_the_reply"),
    ("daemon/platforms.rs", "send_an_offer"),
    ("daemon/platforms.rs", "say_a_file_waits"),
    ("agents/wake.rs", "told_in_the_chat"),
    ("agents/wake.rs", "into_the_live_session"),
    ("daemon/registry.rs", "hand_a_chat_message"),
    ("cli/agent.rs", "a_chat_message_is_not_run_here"),
    ("agents/discord.rs", "answer"),
    ("agents/slack.rs", "slash_answer"),
    ("agents/connector.rs", "the_rest_was_lost"),
    ("agents/connector.rs", "too_large_to_send"),
    ("agents/connector.rs", "a_file_waits_on_the_dashboard"),
    ("agents/connector.rs", "conversation_not_allowed"),
    ("agents/connector.rs", "refused_without_the_shared_shelf"),
    ("daemon/platform_asks.rs", "question_for_the_platform"),
    ("daemon/platform_asks.rs", "controls"),
    ("daemon/platform_asks.rs", "raised"),
    ("daemon/platform_asks.rs", "settle_a_press"),
    ("agents/chat_words.rs", "a_quiet_chat_is_not_resumed"),
    ("agents/chat_words.rs", "still_answering_another_wake"),
    ("agents/chat_words.rs", "no_turn_was_run"),
    ("agents/chat_words.rs", "a_headless_child_takes_no_messages"),
    ("agents/chat_words.rs", "the_rest_of_the_reply_was_lost"),
    ("agents/chat_words.rs", "nobody_answered_within_the_question_time"),
    ("agents/chat_words.rs", "where_the_operator_changes"),
    ("agents/chat_words.rs", "without"),
    ("agents/chat_words.rs", "for_the_chat"),
    ("agents/chat_words.rs", "for_a_person_in_the_chat"),
];

const CHAT_CONSTANTS: [(&str, &str); 24] = [
    ("agents/chat_words.rs", "THE_AGENT_INDEX_IS_DAMAGED"),
    ("agents/chat_words.rs", "THE_EARLIER_CONVERSATION_COULD_NOT_CONTINUE"),
    ("agents/chat_words.rs", "A_NEW_CONVERSATION_WAS_REFUSED"),
    ("agents/chat_words.rs", "THE_ANSWER_COULD_NOT_BE_READ"),
    ("agents/chat_words.rs", "THE_CONVERSATION_COULD_NOT_BE_READ"),
    ("agents/chat_words.rs", "SOME_AGENTS_CANNOT_BE_READ"),
    ("agents/chat_words.rs", "GRANTS_ARE_REVOKED_ON_THE_DASHBOARD"),
    ("agents/chat_words.rs", "A_GROUP_CHAT_DOES_NOT_ACT_ON_THE_HOUSE"),
    ("agents/chat_words.rs", "A_CHAT_IS_TOLD_NO_TERMINAL_STEP"),
    ("agents/chat_words.rs", "NOT_ALLOWED_TO_ANSWER"),
    ("agents/connector.rs", "SHELF_READS_WITHHELD"),
    ("agents/connector.rs", "OUTSIDE_THE_CHAT_FOLDER"),
    ("agents/connector.rs", "NO_SERVER_TOOLS_IN_A_GROUP"),
    ("agents/connector.rs", "NO_UNCONFINED_SHELL_IN_A_GROUP"),
    ("agents/connector.rs", "WRITE_CLASS_DENIED"),
    ("agents/connector.rs", "SENDER_NOT_ALLOWED"),
    ("agents/connector.rs", "PRIVATE_CHATS_READ_MEMORY"),
    ("daemon/devices.rs", "A_CHAT_IN_A_LOCKDOWN"),
    ("daemon/platforms.rs", "CHAT_IS_PAUSED"),
    ("daemon/platforms.rs", "CHAT_WENT_OFF_BEFORE_IT_WAS_ANSWERED"),
    ("daemon/platforms.rs", "A_MESSAGE_THAT_STARTED_NO_WORK"),
    ("daemon/platforms.rs", "A_NEW_CONVERSATION"),
    ("cli/agent.rs", "RUNS_IN_REBEL_MODE"),
    ("cli/agent.rs", "HOLDS_SESSION_GRANTS"),
];

const CHAT_CALLS: [&str; 5] = ["tell_the_chat_it_was_not_run(", "ChatHanded::Refused(", "Live::Refused(", "send_plain(", "send_with_controls("];

const TO_THE_OPERATOR_CALLS: [&str; 13] = ["write", "error", "note", "fault", "tell_the_operator", "file_once_per_pause", "health", "notice", "notice_kind", "comes_right", "eprintln", "expect", "panic"];

const TO_THE_OPERATOR_FIELDS: [&str; 3] = ["Silent", "Refused", "NoManifest"];

const THE_READERS: [&str; 2] = ["a_terminal_step_in", "an_operator_step_in"];

const WORDS_MADE_FIT_FOR_A_CHAT: [&str; 3] = ["for_the_chat", "for_a_person_in_the_chat", "without"];

const OPERATORS_OWN_WORDS: [(&str, &str); 3] = [
    ("daemon/platforms.rs", "the_operators_note_of_a_pause"),
    ("daemon/platforms.rs", "where_the_operator_reads"),
    ("agents/wake.rs", "the_operator_reads_an_unread_log"),
];

struct Product {
    file: String,
    text: String,
    masked: Vec<u8>,
}

fn product(file: &str) -> Product {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(file);
    let text = source::strip_test_blocks(&std::fs::read_to_string(&path).expect("a source file"));
    let masked = source::code_only(&text).into_bytes();
    Product { file: file.to_string(), text, masked }
}

fn closing(masked: &[u8], open: usize) -> Option<usize> {
    let (up, down) = match masked[open] {
        b'(' => (b'(', b')'),
        b'[' => (b'[', b']'),
        _ => (b'{', b'}'),
    };
    let mut depth = 0i64;
    for (at, byte) in masked.iter().enumerate().skip(open) {
        if *byte == up {
            depth += 1;
        } else if *byte == down {
            depth -= 1;
            if depth == 0 {
                return Some(at);
            }
        }
    }
    None
}

fn the_body_of(product: &Product, name: &str) -> Option<(usize, usize)> {
    let masked = std::str::from_utf8(&product.masked).expect("masked source is text");
    let named = [format!("fn {name}("), format!("fn {name}<")];
    let at = named.iter().filter_map(|named| masked.find(named.as_str())).min()?;
    let open = at + masked[at..].find('{')?;
    Some((open, closing(&product.masked, open)?))
}

fn bodies_of(product: &Product, name: &str) -> Vec<(usize, usize)> {
    let masked = std::str::from_utf8(&product.masked).expect("masked source is text");
    let mut found = Vec::new();
    for named in [format!("fn {name}("), format!("fn {name}<")] {
        for (at, _) in masked.match_indices(named.as_str()) {
            if at > 0 && (product.masked[at - 1].is_ascii_alphanumeric() || product.masked[at - 1] == b'_') {
                continue;
            }
            let Some(open) = masked[at..].find('{').map(|open| at + open) else { continue };
            if masked[at..open].contains(';') {
                continue;
            }
            if let Some(close) = closing(&product.masked, open) {
                found.push((open, close));
            }
        }
    }
    found.sort_unstable();
    found
}

fn words_are_returned(returned: &str) -> bool {
    let returned = returned.split(" where ").next().unwrap_or_default().trim();
    let borrowed_str = |text: &str| text.starts_with('&') && text.trim_end_matches('>').trim_end().ends_with("str");
    returned.starts_with("String")
        || returned.starts_with("Cow<")
        || borrowed_str(returned)
        || returned.strip_prefix("Option<").is_some_and(|inner| inner.starts_with("String") || inner.starts_with("Cow<") || borrowed_str(inner))
}

fn the_value_of(product: &Product, name: &str) -> Option<(usize, usize)> {
    let masked = std::str::from_utf8(&product.masked).expect("masked source is text");
    let at = masked.find(&format!("const {name}: "))?;
    let end = at + masked[at..].find(';')?;
    Some((at, end))
}

fn literals_in(product: &Product, from: usize, to: usize) -> Vec<(usize, String)> {
    let bytes = product.text.as_bytes();
    let mut found = Vec::new();
    let mut at = from;
    while at < to {
        let raw = bytes[at] == b'r' && product.masked[at] == b' ' && bytes.get(at + 1).is_some_and(|next| *next == b'"' || *next == b'#');
        if (bytes[at] == b'"' && product.masked[at] == b' ') || raw {
            let start = at;
            let mut end = at + 1;
            while end < to && !(bytes[end] == b'"' && bytes[end - 1] != b'\\' && !(raw && end == start + 1)) {
                end += 1;
            }
            found.push((start, unescaped(&String::from_utf8_lossy(&bytes[start..=end.min(to - 1)]))));
            at = end + 1;
        } else {
            at += 1;
        }
    }
    found
}

fn unescaped(literal: &str) -> String {
    let mut said = String::new();
    let mut lines = literal.split("\\\n");
    said.push_str(lines.next().unwrap_or_default());
    for line in lines {
        said.push_str(line.trim_start());
    }
    said.trim_start_matches('r').trim_matches('#').trim_matches('"').replace("\\\"", "\"").replace("\\n", "\n").replace("{{", "{").replace("}}", "}")
}

fn the_word_before(masked: &[u8], at: usize) -> String {
    let mut end = at;
    while end > 0 && (masked[end - 1] == b' ' || masked[end - 1] == b'\n' || masked[end - 1] == b'!') {
        end -= 1;
    }
    let mut start = end;
    while start > 0 && (masked[start - 1].is_ascii_alphanumeric() || masked[start - 1] == b'_') {
        start -= 1;
    }
    String::from_utf8_lossy(&masked[start..end]).to_string()
}

fn said_to_the_operator(product: &Product, body: usize, at: usize) -> bool {
    inside_a_call_to(product, body, at, &TO_THE_OPERATOR_CALLS, &TO_THE_OPERATOR_FIELDS)
}

fn inside_a_call_to(product: &Product, body: usize, at: usize, calls: &[&str], fields: &[&str]) -> bool {
    let masked = &product.masked;
    let mut depth = 0i64;
    let mut here = at;
    while here > body {
        here -= 1;
        match masked[here] {
            b')' | b']' | b'}' => depth += 1,
            b'(' | b'[' | b'{' if depth > 0 => depth -= 1,
            b'(' if calls.contains(&the_word_before(masked, here).as_str()) => return true,
            b'{' if fields.contains(&the_word_before(masked, here).as_str()) => return true,
            _ => {}
        }
    }
    false
}

fn calls_made_in(product: &Product, from: usize, to: usize) -> Vec<String> {
    let mut called = Vec::new();
    for at in from..to {
        if product.masked[at] != b'(' || at == 0 || !(product.masked[at - 1].is_ascii_alphanumeric() || product.masked[at - 1] == b'_') {
            continue;
        }
        let name = the_word_before(&product.masked, at);
        let start = at - name.len();
        let declared = std::str::from_utf8(&product.masked[from.max(start.saturating_sub(3))..start]).is_ok_and(|before| before.ends_with("fn "));
        if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit() || c.is_ascii_uppercase()) || declared || said_to_the_operator(product, from, start) || inside_a_call_to(product, from, start, &WORDS_MADE_FIT_FOR_A_CHAT, &[]) {
            continue;
        }
        called.push(name);
    }
    called
}

fn words_returned_by(products: &[&Product]) -> std::collections::HashMap<String, Vec<String>> {
    let mut found: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
    for product in products {
        let masked = std::str::from_utf8(&product.masked).expect("masked source is text");
        for (at, _) in masked.match_indices("fn ") {
            if at > 0 && (product.masked[at - 1].is_ascii_alphanumeric() || product.masked[at - 1] == b'_') {
                continue;
            }
            let name: String = masked[at + 3..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            let Some(open) = masked[at..].find('{').map(|open| at + open) else { continue };
            let signature = &masked[at..open];
            if signature.contains(';') {
                continue;
            }
            let Some((_, returned)) = signature.rsplit_once("->") else { continue };
            if words_are_returned(returned) {
                let files = found.entry(name).or_default();
                if !files.contains(&product.file) {
                    files.push(product.file.clone());
                }
            }
        }
    }
    found
}

fn helpers_reached(products: &[Product], from: &[(String, String)]) -> (Vec<(String, String, String)>, usize) {
    let all: Vec<&Product> = products.iter().collect();
    let returning = words_returned_by(&all);
    let mut reached: Vec<(String, String, String)> = Vec::new();
    let mut several = 0;
    let mut through: std::collections::HashMap<(String, String), String> = from.iter().map(|(file, name)| ((file.clone(), name.clone()), format!("{file} {name}"))).collect();
    let mut waiting: Vec<(String, String)> = from.to_vec();
    let mut seen: std::collections::HashSet<(String, String)> = from.iter().cloned().collect();
    while let Some((file, name)) = waiting.pop() {
        let Some(product) = all.iter().find(|product| product.file == file) else { continue };
        let called_here: Vec<String> = bodies_of(product, &name).into_iter().flat_map(|(open, close)| calls_made_in(product, open, close)).collect();
        for called in called_here {
            if THE_READERS.contains(&called.as_str()) || OPERATORS_OWN_WORDS.iter().any(|(_, name)| *name == called) {
                continue;
            }
            let Some(defined) = returning.get(&called) else { continue };
            if defined.len() > 1 {
                several += 1;
            }
            for target in defined {
                let key = (target.clone(), called.clone());
                if seen.insert(key.clone()) {
                    let path = format!("{} -> {target} {}", through.get(&(file.clone(), name.clone())).cloned().unwrap_or_default(), key.1);
                    through.insert(key.clone(), path.clone());
                    reached.push((key.0.clone(), key.1.clone(), path));
                    waiting.push(key);
                }
            }
        }
    }
    (reached, several)
}

fn steps_said_in(product: &Product, from: usize, to: usize, body: usize) -> Vec<String> {
    literals_in(product, from, to)
        .into_iter()
        .filter(|(at, _)| !said_to_the_operator(product, body, *at))
        .filter_map(|(at, said)| {
            let line = product.text[..at].matches('\n').count() + 1;
            a_terminal_step_in(&said).map(|step| format!("{}:{line} names {step}: {said}", product.file))
        })
        .collect()
}

fn files() -> Vec<&'static str> {
    let mut files: Vec<&str> = CHAT_FUNCTIONS.iter().chain(CHAT_CONSTANTS.iter()).map(|(file, _)| *file).collect();
    files.sort_unstable();
    files.dedup();
    files
}

struct Walked {
    steps: Vec<String>,
    literals: usize,
    missing: Vec<String>,
    calls: Vec<(&'static str, usize)>,
    named: Vec<String>,
    helpers: Vec<(String, String)>,
    paths: Vec<String>,
    several: usize,
    bodies: Vec<(String, String, usize)>,
}

fn constants_named_in(product: &Product, from: usize, to: usize) -> Vec<String> {
    let mut named = Vec::new();
    let mut at = from;
    while at < to {
        let begins = product.masked[at].is_ascii_uppercase() && (at == 0 || !(product.masked[at - 1].is_ascii_alphanumeric() || product.masked[at - 1] == b'_'));
        if !begins {
            at += 1;
            continue;
        }
        let mut end = at;
        while end < to && (product.masked[end].is_ascii_uppercase() || product.masked[end].is_ascii_digit() || product.masked[end] == b'_') {
            end += 1;
        }
        let word = String::from_utf8_lossy(&product.masked[at..end]).to_string();
        let a_word = end < to && !(product.masked[end].is_ascii_lowercase());
        if a_word && word.len() > 2 && word.contains('_') && !said_to_the_operator(product, from, at) {
            named.push(word);
        }
        at = end.max(at + 1);
    }
    named
}

fn walk(products: &[Product], everything: &[Product]) -> Walked {
    let mut walked = Walked { steps: Vec::new(), literals: 0, missing: Vec::new(), calls: Vec::new(), named: Vec::new(), helpers: Vec::new(), paths: Vec::new(), several: 0, bodies: Vec::new() };
    let listed: Vec<(String, String)> = CHAT_FUNCTIONS.iter().map(|(file, name)| (file.to_string(), name.to_string())).collect();
    let (reached, several) = helpers_reached(products, &listed);
    walked.several = several;
    let helpers: Vec<(String, String)> = reached.iter().map(|(file, name, _)| (file.clone(), name.clone())).collect();
    let paths: Vec<String> = listed.iter().map(|(file, name)| format!("{file} {name}")).chain(reached.iter().map(|(_, _, path)| path.clone())).collect();
    for ((file, name), path) in listed.iter().chain(helpers.iter()).zip(paths.iter()) {
        let Some(product) = products.iter().chain(everything.iter()).find(|product| &product.file == file) else { continue };
        let bodies = bodies_of(product, name);
        if bodies.is_empty() {
            walked.missing.push(format!("{file} fn {name}"));
        }
        walked.bodies.push((file.clone(), name.clone(), bodies.len()));
        for (open, close) in bodies {
            walked.literals += literals_in(product, open, close).len();
            walked.steps.extend(steps_said_in(product, open, close, open).into_iter().map(|step| format!("{step} (reached through {path})")));
            walked.named.extend(constants_named_in(product, open, close));
        }
    }
    walked.helpers = helpers;
    walked.paths = paths;
    walked.named.sort_unstable();
    walked.named.dedup();
    for name in walked.named.clone() {
        for product in everything {
            if let Some((from, to)) = the_value_of(product, &name).filter(|(from, to)| product.text[*from..*to].contains(": &str")) {
                walked.literals += literals_in(product, from, to).len();
                walked.steps.extend(steps_said_in(product, from, to, from));
            }
        }
    }
    for (file, name) in CHAT_CONSTANTS {
        let Some(product) = products.iter().find(|product| product.file == file) else { continue };
        match the_value_of(product, name) {
            Some((from, to)) => {
                walked.literals += literals_in(product, from, to).len();
                walked.steps.extend(steps_said_in(product, from, to, from));
            }
            None => walked.missing.push(format!("{file} const {name}")),
        }
    }
    for call in CHAT_CALLS {
        let mut count = 0;
        for product in everything {
            let masked = std::str::from_utf8(&product.masked).expect("masked source is text");
            for (at, _) in masked.match_indices(call) {
                let open = at + call.len() - 1;
                let Some(close) = closing(&product.masked, open) else { continue };
                count += 1;
                walked.steps.extend(steps_said_in(product, open, close, open));
            }
        }
        walked.calls.push((call, count));
    }
    walked
}

fn every_product_file() -> Vec<Product> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    let mut folders = vec![src.clone()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).expect("the source tree is readable") {
            let path = entry.expect("a directory entry").path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                found.push(product(&path.strip_prefix(&src).expect("under src").display().to_string()));
            }
        }
    }
    found
}

#[test]
fn no_string_the_source_hands_a_chat_names_a_command_a_setting_a_path_or_a_restart() {
    let everything = every_product_file();
    let chat: Vec<Product> = files().into_iter().map(product).collect();
    let walked = walk(&chat, &everything);
    eprintln!("walked {} literals in {} chat functions, the {} string-returning helpers in the chat modules they reach ({} calls with more than one such definition there, every one read), {} chat constants and the {} constants they name; chat calls {:?}; {} name a terminal step; helpers reached {:?}", walked.literals, CHAT_FUNCTIONS.len(), walked.helpers.len(), walked.several, CHAT_CONSTANTS.len(), walked.named.len(), walked.calls, walked.steps.len(), walked.helpers.iter().map(|(_, name)| name.as_str()).collect::<Vec<_>>());
    assert!(walked.missing.is_empty(), "the walk lost a chat function or constant, so it no longer reads what reaches a chat: {:?}", walked.missing);
    assert!(walked.calls.iter().all(|(_, count)| *count > 0), "a chat call is no longer in the source, so the walk reads nothing through it: {:?}", walked.calls);
    assert!(walked.literals >= 60, "the walk read only {} literals, so it is not reading the chat text", walked.literals);
    assert!(walked.helpers.len() >= 7, "the walk reached only {} helpers, so it is no longer following the chat functions' calls: {:?}", walked.helpers.len(), walked.helpers);
    let twice: Vec<&(String, String, usize)> = walked.bodies.iter().filter(|(file, name, _)| file == "agents/connector.rs" && name == "as_str").collect();
    assert!(twice.iter().any(|(_, _, read)| *read == 2), "connector.rs defines as_str twice and the walk did not read both bodies: {twice:?}");
    assert!(walked.steps.is_empty(), "a chat is handed a terminal step:\n{}", walked.steps.join("\n"));
}

#[test]
fn control_a_new_inline_step_in_a_chat_answer_is_found_and_one_for_the_operator_is_not() {
    let platforms = product("daemon/platforms.rs");
    let (open, _) = the_body_of(&platforms, "answer").expect("answer() is in platforms.rs");
    let planted = |line: &str| {
        let mut text = platforms.text.clone();
        text.insert_str(open + 1, line);
        Product { file: platforms.file.clone(), masked: source::code_only(&text).into_bytes(), text }
    };
    let to_the_chat = planted("\n    let text = \"This message started no work. The operator must run `resolute doctor`.\".to_string();\n");
    let walked = walk(std::slice::from_ref(&to_the_chat), &[]);
    assert!(walked.steps.iter().any(|step| step.contains("resolute doctor")), "a new inline `resolute doctor` in a chat answer was not found: {:?}", walked.steps);
    let to_the_operator = planted("\n    log.error(&format!(\"run `resolute doctor` on {name}\"));\n");
    let walked = walk(std::slice::from_ref(&to_the_operator), &[]);
    assert!(walked.steps.is_empty(), "a line written to the operator's log was read as chat: {:?}", walked.steps);
}

#[test]
fn control_a_terminal_step_returned_by_a_new_helper_a_chat_answer_calls_is_found() {
    let platforms = product("daemon/platforms.rs");
    let (open, _) = the_body_of(&platforms, "answer").expect("answer() is in platforms.rs");
    let helper = "\nfn a_line_nobody_listed() -> String {\n    \"This message started no work. The operator must run `resolute doctor`.\".to_string()\n}\n";
    let mut text = platforms.text.clone();
    text.insert_str(open + 1, "\n    let text = a_line_nobody_listed();\n");
    text.push_str(helper);
    let planted = Product { file: platforms.file.clone(), masked: source::code_only(&text).into_bytes(), text };
    let walked = walk(std::slice::from_ref(&planted), &[]);
    assert!(walked.helpers.iter().any(|(_, name)| name == "a_line_nobody_listed"), "a new helper a chat answer calls was not followed: {:?}", walked.helpers);
    assert!(walked.steps.iter().any(|step| step.contains("resolute doctor")), "a terminal step returned by a new helper a chat answer calls was not found: {:?}", walked.steps);
    let mut text = platforms.text.clone();
    text.insert_str(open + 1, "\n    log.error(&a_line_nobody_listed());\n");
    text.push_str(helper);
    let to_the_operator = Product { file: platforms.file.clone(), masked: source::code_only(&text).into_bytes(), text };
    let walked = walk(std::slice::from_ref(&to_the_operator), &[]);
    assert!(!walked.helpers.iter().any(|(_, name)| name == "a_line_nobody_listed"), "a helper whose words go only to the operator's log was read as chat: {:?}", walked.helpers);
}

fn with_text_added(file: &str, at_answer: Option<&str>, appended: &str) -> Product {
    let product = product(file);
    let mut text = product.text.clone();
    if let Some(line) = at_answer {
        let (open, _) = the_body_of(&product, "answer").expect("answer() is in this chat module");
        text.insert_str(open + 1, line);
    }
    text.push_str(appended);
    Product { file: product.file.clone(), masked: source::code_only(&text).into_bytes(), text }
}

#[test]
fn control_a_step_in_a_helper_defined_elsewhere_twice_or_in_a_second_body_is_found() {
    let step = "This message started no work. The operator must run `resolute doctor`.";
    let elsewhere = [
        with_text_added("daemon/platforms.rs", Some("\n    let text = a_line_kept_elsewhere();\n"), ""),
        with_text_added("agents/chat_words.rs", None, &format!("\npub fn a_line_kept_elsewhere() -> &'static str {{\n    \"{step}\"\n}}\n")),
    ];
    let walked = walk(&elsewhere, &[]);
    assert!(walked.steps.iter().any(|said| said.contains("chat_words.rs") && said.contains("resolute doctor")), "a step in a helper another chat module defines was not found: {:?}", walked.steps);
    let in_two = [
        with_text_added("daemon/platforms.rs", Some("\n    let text = a_line_defined_twice();\n"), ""),
        with_text_added("agents/chat_words.rs", None, "\npub fn a_line_defined_twice() -> String {\n    \"Nothing more to do here.\".to_string()\n}\n"),
        with_text_added("agents/connector.rs", None, &format!("\npub fn a_line_defined_twice() -> String {{\n    \"{step}\".to_string()\n}}\n")),
    ];
    let walked = walk(&in_two, &[]);
    assert!(walked.steps.iter().any(|said| said.contains("connector.rs") && said.contains("resolute doctor")), "a helper name defined in two chat modules was not followed into both, so the one naming a step went unread: {:?}", walked.steps);
    let one_file = [with_text_added(
        "daemon/platforms.rs",
        Some("\n    let text = a_line_with_two_bodies();\n"),
        &format!("\nmod a {{\n    pub fn a_line_with_two_bodies() -> &'static str {{\n        \"Nothing more to do here.\"\n    }}\n}}\nmod b {{\n    pub fn a_line_with_two_bodies() -> &'static str {{\n        \"{step}\"\n    }}\n}}\n"),
    )];
    let walked = walk(&one_file, &[]);
    assert!(walked.steps.iter().any(|said| said.contains("resolute doctor")), "the second body of a helper name defined twice in one file went unread: {:?}", walked.steps);
}

#[test]
fn control_every_helper_kept_out_as_the_operators_own_words_is_called_by_the_chat_code_and_names_a_step() {
    let chat: Vec<Product> = files().into_iter().map(product).collect();
    let mut wrong = Vec::new();
    for (file, name) in OPERATORS_OWN_WORDS {
        let Some(product) = chat.iter().find(|product| product.file == file) else {
            wrong.push(format!("{file} is not a chat module the walk reads, so {name} need not be kept out"));
            continue;
        };
        let Some((open, close)) = the_body_of(product, name) else {
            wrong.push(format!("{file} fn {name} is gone; take it off the list"));
            continue;
        };
        if steps_said_in(product, open, close, open).is_empty() {
            wrong.push(format!("{file} fn {name} names no terminal step, so keeping it out of the walk hides nothing; take it off the list"));
        }
        let called = chat.iter().any(|product| {
            let masked = std::str::from_utf8(&product.masked).expect("masked source is text");
            masked.match_indices(&format!("{name}(")).any(|(at, _)| !masked[..at].ends_with("fn "))
        });
        if !called {
            wrong.push(format!("{file} fn {name} is called nowhere in the chat modules; take it off the list"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn control_the_walk_names_every_chat_word_the_product_says() {
    let walked: Vec<&str> = CHAT_FUNCTIONS.iter().chain(CHAT_CONSTANTS.iter()).filter(|(file, _)| *file == "agents/chat_words.rs").map(|(_, name)| *name).collect();
    let mut unwalked = Vec::new();
    for product in every_product_file().iter().filter(|product| product.file != "agents/chat_words.rs") {
        for after in product.text.split("chat_words::").skip(1) {
            let name: String = after.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            if !walked.contains(&name.as_str()) && !THE_READERS.contains(&name.as_str()) {
                unwalked.push(format!("{} says chat_words::{name}", product.file));
            }
        }
    }
    assert!(unwalked.is_empty(), "the product says chat words the walk does not read: {unwalked:?}");
}

#[test]
fn control_the_reader_finds_the_steps_the_operators_own_words_still_name() {
    let operators = [
        ("platforms::chat_over_its_limit", resolute::daemon::platforms::chat_over_its_limit(resolute::agents::access::Period::Daily)),
        ("platforms::CHAT_CAP_UNREADABLE", resolute::daemon::platforms::CHAT_CAP_UNREADABLE.to_string()),
        ("platforms::CHAT_HAS_NO_SPENDING_CAP", resolute::daemon::platforms::CHAT_HAS_NO_SPENDING_CAP.to_string()),
        ("devices::LOCKED_DOWN", resolute::daemon::devices::LOCKED_DOWN.to_string()),
        ("connector::NO_ALLOWLIST_WARNING", connector::NO_ALLOWLIST_WARNING.to_string()),
        ("connector::PERSON_ALLOWLIST_WARNING", connector::PERSON_ALLOWLIST_WARNING.to_string()),
    ];
    let missed: Vec<&str> = operators.iter().filter(|(_, said)| an_operator_step_in(said).is_none()).map(|(name, _)| *name).collect();
    assert!(missed.is_empty(), "the reader cannot see a step the operator's words name, so a clean walk proves nothing: {missed:?}");
    let still_there: Vec<String> = operators
        .iter()
        .filter_map(|(name, said)| an_operator_step_in(&for_the_chat(said)).map(|shape| format!("{name}: {shape}: {}", for_the_chat(said))))
        .collect();
    assert!(still_there.is_empty(), "the words given to a chat still name a step:\n{}", still_there.join("\n"));
    let kept = for_the_chat(&resolute::daemon::platforms::chat_over_its_limit(resolute::agents::access::Period::Daily));
    assert!(kept.contains("reached its daily cost limit") && kept.contains("Settings > Configurations"), "the chat lost what happened or where it is fixed: {kept}");
}

#[test]
fn a_chat_session_is_told_never_to_hand_out_a_terminal_step_and_an_operator_session_is_not() {
    let chat = resolute::context::surfaces_line(&[resolute::context::A_CHAT_PLATFORM.to_string()]).unwrap_or_default();
    assert!(chat.contains(chat_words::A_CHAT_IS_TOLD_NO_TERMINAL_STEP), "a chat session is not told to keep terminal steps from the chat: {chat}");
    let terminal = resolute::context::surfaces_line(&["a terminal on this machine (in control)".to_string()]).unwrap_or_default();
    assert!(!terminal.is_empty() && !terminal.contains(chat_words::A_CHAT_IS_TOLD_NO_TERMINAL_STEP), "an operator at a terminal was told the chat rule: {terminal}");
}
