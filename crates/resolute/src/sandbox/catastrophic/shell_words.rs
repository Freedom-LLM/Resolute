use std::collections::{HashMap, HashSet};

#[derive(Default)]
struct State {
    values: HashMap<String, String>,
    references: HashMap<String, String>,
    unset: HashSet<String>,
    aliases: HashMap<String, String>,
    functions: HashMap<String, String>,
    files: HashMap<String, String>,
    positional: Vec<String>,
    ifs: Option<String>,
    remaining: usize,
    effects: Vec<String>,
    unreadable_run: bool,
    shell_layers: usize,
    unknown_names: HashSet<String>,
    destructive_unread: bool,
    work_exhausted: bool,
    hidden_interpreter_code: bool,
    stdin_is_nonterminal: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Unread {
    Work,
    Program,
    Destructive,
    HiddenCode { destructive: bool },
}

struct ShellScopeSnapshot {
    values: HashMap<String, String>,
    references: HashMap<String, String>,
    unset: HashSet<String>,
    aliases: HashMap<String, String>,
    functions: HashMap<String, String>,
    positional: Vec<String>,
    ifs: Option<String>,
}

const PIPE: &str = "|";

const JUDGED_BY_ITS_ARGUMENTS: &[&str] = &[
    "rm", "rmdir", "unlink", "find", "chmod", "chown", "chgrp", "chattr", "dd", "dcfldd", "ddrescue", "shred", "truncate",
    "tee", "cp", "mv", "ln", "install", "sed", "xargs", "kill", "killall", "killall5", "pkill", "shutdown", "reboot", "halt",
    "poweroff", "init", "systemctl", "loginctl", "userdel", "deluser", "git", "docker", "terraform", "curl", "wget",
    "wipefs", "sgdisk", "parted", "sfdisk", "fdisk", "gdisk", "cgdisk", "cfdisk", "blkdiscard", "mke2fs", "mkswap", "mkdosfs", "mkntfs",
];

pub(super) fn legacy_powershell_command_text_requires_review(program: &str, arguments: &[String]) -> bool {
    matches!(program.to_ascii_lowercase().as_str(), "powershell" | "powershell.exe")
        && !arguments.iter().any(|word| super::a_powershell_command_option(word))
        && arguments.iter().any(|word| word.contains([';', '|', '&', '\n', '\r']))
}

pub(super) fn resolve_program_text(text: &str) -> Result<String, Unread> {
    let mut state = State { remaining: super::DISCOVERY_BYTES, ..State::default() };
    let result = state.resolve_shell_script(text, 0);
    if state.work_exhausted { return Err(Unread::Work); }
    result.map_err(|()| if state.hidden_interpreter_code { Unread::HiddenCode { destructive: state.destructive_unread } } else if state.destructive_unread { Unread::Destructive } else { Unread::Program })
}

const DELETES_OR_WIPES_ANY_OPERAND: &[&str] = &[
    "rm", "shred", "wipefs", "sgdisk", "parted", "sfdisk", "fdisk", "gdisk", "cgdisk", "cfdisk", "blkdiscard",
    "mke2fs", "mkswap", "mkdosfs", "mkntfs", "userdel", "deluser", "chmod", "chown", "chgrp", "tee", "truncate", "ddrescue",
];

const WRITES_ITS_LAST_OPERAND: &[&str] = &["cp", "mv", "ln", "install"];

fn an_unread_value_picks_what_it_destroys(program: &str, words: &[String], unread: &[usize]) -> bool {
    if unread.is_empty() { return false; }
    if DELETES_OR_WIPES_ANY_OPERAND.contains(&program) || program.starts_with("mkfs") { return true; }
    let at = |index: usize| words.get(index).map(String::as_str).unwrap_or_default();
    match program {
        "find" => words.iter().any(|word| matches!(word.as_str(), "-delete" | "-exec" | "-execdir" | "-ok" | "-okdir")),
        "dd" | "dcfldd" => unread.iter().any(|index| at(*index).starts_with("of=")),
        "sed" => words.iter().any(|word| word.starts_with("-i") || word == "--in-place"),
        _ if WRITES_ITS_LAST_OPERAND.contains(&program) => {
            let last = (1..words.len()).rev().find(|index| !at(*index).starts_with('-'));
            unread.iter().any(|index| Some(*index) == last || at(index.saturating_sub(1)) == "-t" || at(*index).starts_with("-t") || at(*index).starts_with("--target-directory"))
        }
        _ => false,
    }
}

pub(super) fn printf_changes_shell(arguments: &[String]) -> bool {
    let mut arguments = arguments.iter().map(String::as_str);
    let Some(mut format) = arguments.next() else { return false; };
    if format.starts_with("-v") { return true; }
    if format == "--" {
        let Some(next) = arguments.next() else { return false; };
        format = next;
    }
    let mut chars = format.chars();
    while let Some(character) = chars.next() {
        if character != '%' { continue; }
        let Some(mut conversion) = chars.next() else { break; };
        if conversion == '%' { continue; }
        while conversion.is_ascii_digit() || matches!(conversion, '-' | '+' | ' ' | '#' | '0' | '\'' | '.' | '*' | 'h' | 'l' | 'L' | 'j' | 'z' | 't') {
            let Some(next) = chars.next() else { return false; };
            conversion = next;
        }
        if conversion == '(' {
            if !chars.by_ref().any(|inner| inner == ')') { return false; }
            if chars.next() != Some('T') { return false; }
            continue;
        }
        if !conversion.is_ascii_alphabetic() { return false; }
        if conversion == 'n' { return true; }
    }
    false
}

pub(super) fn literal_programs(text: &str) -> Option<Vec<String>> {
    if text.len() > 65536 || text.chars().any(|c| (c.is_whitespace() || c.is_control()) && !matches!(c, ' ' | '\t' | '\n')) || text.contains(['$', '`', '<', '>', '(', ')', '{', '}', '#', '*', '?', '[', ']']) || text.replace("\\n", "").contains('\\') { return None; }
    let words = split_shell_tokens(text).ok()?;
    let mut programs = Vec::new();
    let mut command: Vec<String> = Vec::new();
    let mut state = State { remaining: super::DISCOVERY_BYTES, ..State::default() };
    for word in words.into_iter().chain(std::iter::once(";".into())) {
        if matches!(word.as_str(), ";" | "&&" | "||" | "|" | "|&" | "\n") {
            if command.is_empty() { continue; }
            let name: &str = &command[0];
            const SAFE: &[&str] = &["ls", "cat", "grep", "egrep", "fgrep", "rg", "wc", "head", "tail", "sort", "uniq", "diff", "cmp", "mkdir", "touch", "cut", "tr", "pwd", "true", "false", "file", "stat", "du", "df", "echo", "printf", "which", "whereis", "whatis", "apropos", "test"];
            let guarded_git = name == "git" && crate::sandbox::git_read::bash_read_arguments(text).is_some();
            if (!guarded_git && (!SAFE.contains(&name) || JUDGED_BY_ITS_ARGUMENTS.contains(&name))) || (!super::runs_none_of_its_words(name, &command[1..], true) || (name == "printf" && printf_changes_shell(&command[1..]))) { return None; }
            programs.push(name.to_string());
            command.clear();
        } else {
            if word == "&" { return None; }
            command.push(state.resolve_shell_word(&word, 0).ok()?);
        }
    }
    programs.sort();
    programs.dedup();
    (!programs.is_empty()).then_some(programs)
}

struct RedirectArgumentRoles {
    arguments: Vec<bool>,
    stdin_sources: Vec<bool>,
    descriptors: Vec<bool>,
    exact_descriptor_adjacency: bool,
}

fn redirect_argument_roles(text: &str, words: &[String]) -> Option<RedirectArgumentRoles> {
    let mut arguments = vec![true; words.len()];
    let mut stdin_sources = vec![false; words.len()];
    let mut descriptors = vec![false; words.len()];
    let mut kept: Vec<usize> = Vec::new();
    let mut target = false;
    let mut after = 0;
    let mut previous_end = None;
    let mut exact_descriptor_adjacency = true;
    let mut document = None;
    let mut document_tokens = 0usize;
    for (index, token) in words.iter().enumerate() {
        if document_tokens > 0 { document_tokens -= 1; continue; }
        let start = after + text[after..].find(token.as_str())?;
        let end = start + token.len();
        after = end;
        if std::mem::take(&mut target) {
            arguments[index] = false;
            previous_end = Some(end);
            continue;
        }
        if matches!(token.as_str(), "<<" | "<<-") { document = Some(token == "<<-"); }
        let descriptor = (previous_end == Some(start)).then(|| kept.last().copied()).flatten()
            .filter(|at| at.checked_add(1) == Some(index) && !words[*at].is_empty() && words[*at].bytes().all(|byte| byte.is_ascii_digit()));
        if matches!(token.as_str(), "<" | "<>" | "<&" | "<<" | "<<-" | "<<<") {
            stdin_sources[index] = descriptor.is_none_or(|at| words[at].bytes().all(|byte| byte == b'0'));
        }
        if matches!(token.as_str(), ">" | ">>" | ">|" | "<" | "<>" | "<&" | ">&" | "&>" | "<<" | "<<-" | "<<<")
            && let Some(at) = descriptor { descriptors[at] = true; }
        if matches!(token.as_str(), ">" | ">>" | ">|" | "<" | "<>" | "<&" | ">&" | "&>") {
            arguments[index] = false;
            if previous_end == Some(start)
                && kept.last().is_some_and(|at: &usize| {
                    let word = &words[*at];
                    (!word.is_empty() && word.bytes().all(|byte| byte.is_ascii_digit()))
                        || (word == "&" && matches!(token.as_str(), ">" | ">>"))
                })
            {
                let removed = kept.pop()?;
                exact_descriptor_adjacency &= removed.checked_add(1) == Some(index);
                arguments[removed] = false;
            }
            target = true;
        } else {
            kept.push(index);
        }
        previous_end = Some(end);
        if token == "\n" && let Some(strip_tabs) = document.take() {
            let delimiter = words.get(index + 2)?;
            if words.get(index + 3).map(String::as_str) != Some("\n") { return None; }
            let mut found = false;
            for line in text.get(after..)?.split_inclusive('\n') {
                after = after.checked_add(line.len())?;
                let line = line.strip_suffix('\n').unwrap_or(line);
                if (if strip_tabs { line.trim_start_matches('\t') } else { line }) == delimiter {
                    found = true;
                    break;
                }
            }
            if !found { return None; }
            document_tokens = 3;
            previous_end = None;
        }
    }
    (!target).then_some(RedirectArgumentRoles { arguments, stdin_sources, descriptors, exact_descriptor_adjacency })
}

fn joined_shell_tokens<'a>(words: impl IntoIterator<Item = (&'a str, bool)>) -> String {
    let mut text = String::new();
    let mut follows_descriptor = false;
    for (word, descriptor) in words {
        if !text.is_empty() && !follows_descriptor { text.push(' '); }
        text.push_str(word);
        follows_descriptor = descriptor;
    }
    text
}

pub(super) fn redirect_argument_roles_are_exact(text: &str) -> bool {
    split_shell_tokens(text).ok().and_then(|words| redirect_argument_roles(text, &words)).is_some_and(|roles| roles.exact_descriptor_adjacency)
}

pub(super) fn words_without_redirects(text: &str) -> Option<Vec<String>> {
    let words = split_shell_tokens(text).ok()?;
    let lexical = redirect_argument_roles(text, &words)?;
    Some(words.into_iter().zip(lexical.arguments).filter_map(|(word, keep)| keep.then_some(word)).collect())
}

pub(super) fn words_the_shell_reads(text: &str) -> Option<Vec<String>> {
    if text.len() > 65536 { return None; }
    let tokens = words_without_redirects(text)?;
    let mut state = State { remaining: super::DISCOVERY_BYTES, ..State::default() };
    let program = tokens.first().and_then(|token| state.resolve_shell_word(token, 0).ok()).unwrap_or_default();
    let data_arguments = command_arguments_are_data(&program, &tokens, &mut state)
        && !tokens.iter().any(|token| matches!(token.as_str(), ";" | "|" | "|&" | "&" | "&&" | "||" | "(" | ")" | "\n"));
    tokens
        .into_iter()
        .map(|token| match token.chars().next() {
            Some(';' | '|' | '&' | '(' | ')' | '<' | '>' | '\n') => Some(token),
            _ => {
                if data_arguments && parameter_argument_is_data(&token) {
                    return Some(token);
                }
                let plain = unquoted_characters(&token);
                if a_brace_expansion(&plain) { return None; }
                let read = state.resolve_shell_word(&token, 0).ok()?;
                if plain.iter().any(|c| matches!(c, '$' | '`')) && read.chars().any(|c| c.is_whitespace() || matches!(c, '*' | '?' | '[')) { return None; }
                if plain.iter().any(|c| matches!(c, '*' | '?' | '[')) && a_glob_can_name_a_writing_flag(&program, &read) { return None; }
                Some(read)
            }
        })
        .collect()
}

pub(super) fn print_commands_are_plain(text: &str) -> bool {
    if text.len() > super::DISCOVERY_BYTES { return false; }
    let Ok(tokens) = split_shell_tokens(text) else { return false; };
    if tokens.iter().any(|word| matches!(word.as_str(), "|" | "|&")) || tokens.windows(3).any(|words| words[1] == "(" && words[2] == ")") { return false; }
    if tokens.windows(3).any(|words| matches!(words[0].as_str(), ">" | ">>" | ">|" | ">&" | "&>" | "&>>" | "<>") && words[1] == ">" && words[2] == "(") { return false; }
    let mut command_start = true;
    let mut environment_changed = false;
    let mut state = State { remaining: super::DISCOVERY_BYTES, ..State::default() };
    for word in tokens {
        if matches!(word.as_str(), ";" | "|" | "|&" | "&" | "&&" | "||" | "\n" | "(" | "{" ) { command_start = true; continue; }
        if !command_start { continue; }
        if split_shell_assignment(&word).is_some() { environment_changed = true; continue; }
        let Some(word) = literal_data_format(&word, &mut state) else { return false; };
        if matches!(word.as_str(), "command" | "builtin" | "--" | "-p" | "then" | "else" | "do" | "if" | "while" | "until" | "!") { continue; }
        if matches!(word.as_str(), "alias" | "unalias" | "function" | "eval" | "source" | "." | "enable" | "export" | "declare" | "typeset" | "readonly" | "local" | "unset" | "read" | "readarray" | "mapfile" | "getopts" | "trap" | "let" | "set" | "shift" | "hash") || (word == "env" && environment_changed) { return false; }
        command_start = false;
    }
    true
}

pub(super) fn without_printed_arguments(text: &str) -> Option<String> {
    if text.len() > super::DISCOVERY_BYTES { return None; }
    let tokens = split_shell_tokens(text).ok()?;
    let words = words_without_redirects(text).or_else(|| {
        if !tokens.last().is_some_and(|word| redirects_one_shell_word(word)) { return None; }
        words_without_redirects(&tokens.split_last()?.1.join(" "))
    })?;
    if words.iter().any(|word| matches!(word.as_str(), ";" | "|" | "|&" | "&" | "&&" | "||" | "\n")) { return None; }
    let program_at = words.iter().take_while(|word| split_shell_assignment(word).is_some()).count();
    let mut state = State { remaining: super::DISCOVERY_BYTES, ..State::default() };
    let program = state.resolve_shell_word(words.get(program_at)?, 0).ok()?;
    if words.iter().any(|word| matches!(word.as_str(), "<<" | "<<-" | "<<<")) { return None; }
    let prints = program == "pwd" || matches!(program.as_str(), "echo" | "printf" | "command" | "builtin" | "env") && command_arguments_are_data(&program, &words[program_at..], &mut state);
    if !prints { return None; }
    let mut kept = Vec::new();
    let mut word_at = 0;
    let mut target = false;
    let mut group = 0usize;
    for token in tokens {
        if token == "(" { group = group.checked_add(1)?; target = false; kept.push(token); continue; }
        if group > 0 {
            if token == ")" { group -= 1; }
            kept.push(token);
            continue;
        }
        if token == ")" { return None; }
        if std::mem::take(&mut target) { kept.push(token); continue; }
        if redirects_one_shell_word(&token) {
            target = true;
            kept.push(token);
            continue;
        }
        let prefix = word_at <= program_at;
        if words.get(word_at) == Some(&token) { word_at += 1; }
        if prefix || argument_requires_reading(&token) { kept.push(token); }
    }
    Some(kept.join(" "))
}

fn next_argument_character(chars: &std::iter::Peekable<std::str::Chars<'_>>) -> Option<char> {
    let mut chars = (*chars).clone();
    loop {
        match chars.next() {
            Some('\\') => match chars.next() {
                Some('\n') => {},
                Some('\r') if chars.next() == Some('\n') => {},
                _ => return Some('\\'),
            },
            next => return next,
        }
    }
}

fn argument_has_aggregate_positional_carrier(token: &str) -> bool {
    argument_has_positional_carrier(token, true, false)
}

fn argument_has_interpreter_positional_carrier(token: &str) -> bool {
    argument_has_positional_carrier(token, true, true)
}

fn argument_has_numbered_positional_carrier(token: &str) -> bool {
    argument_has_positional_carrier(token, false, true)
}

fn argument_has_positional_carrier(token: &str, aggregate: bool, numbered: bool) -> bool {
    let mut chars = token.chars().peekable();
    let mut quote = None;
    let mut ansi = false;
    let mut dollar = false;
    while let Some(character) = chars.next() {
        let after_dollar = std::mem::replace(&mut dollar, false);
        if character == '\\' && (quote != Some('\'') || ansi) {
            let next = chars.next();
            if next == Some('\n') || next == Some('\r') && chars.peek() == Some(&'\n') {
                if next == Some('\r') { chars.next(); }
                dollar = after_dollar;
            }
            continue;
        }
        if quote == Some('\'') {
            if character == '\'' { quote = None; ansi = false; }
            continue;
        }
        if character == '"' { quote = if quote.is_some() { None } else { Some('"') }; continue; }
        if character == '\'' && quote.is_none() { quote = Some('\''); ansi = after_dollar; continue; }
        if character == '$' {
            let next = next_argument_character(&chars);
            if next == Some('$') {
                for next in chars.by_ref() { if next == '$' { break; } }
                continue;
            }
            if aggregate && matches!(next, Some('@' | '*')) || numbered && next.is_some_and(|character| character.is_ascii_digit()) { return true; }
            if next == Some('{') {
                let mut parameter = chars.clone();
                for next in parameter.by_ref() { if next == '{' { break; } }
                let next = next_argument_character(&parameter);
                if aggregate && matches!(next, Some('@' | '*')) || numbered && next.is_some_and(|character| character.is_ascii_digit()) { return true; }
                if next == Some('!') {
                    for prefix in parameter.by_ref() { if Some(prefix) == next { break; } }
                    let next = next_argument_character(&parameter);
                    if aggregate && matches!(next, Some('@' | '*')) || numbered && next.is_some_and(|character| character.is_ascii_digit()) { return true; }
                }
            }
        }
        dollar = character == '$';
    }
    false
}

fn argument_requires_reading(token: &str) -> bool {
    let mut chars = token.chars().peekable();
    let mut quote = None;
    let mut ansi = false;
    let mut dollar = false;
    while let Some(character) = chars.next() {
        let after_dollar = std::mem::replace(&mut dollar, false);
        if character == '\\' && (quote != Some('\'') || ansi) {
            let next = chars.next();
            if next == Some('\n') || next == Some('\r') && chars.peek() == Some(&'\n') {
                if next == Some('\r') { chars.next(); }
                dollar = after_dollar;
            }
            continue;
        }
        if quote == Some('\'') {
            if character == '\'' { quote = None; ansi = false; }
            continue;
        }
        if character == '"' { quote = if quote.is_some() { None } else { Some('"') }; continue; }
        if character == '\'' && quote.is_none() { quote = Some('\''); ansi = after_dollar; continue; }
        if character == '`' || quote.is_none() && matches!(character, '*' | '?' | '[') { return true; }
        if character == '$' {
            let mut parameter = chars.clone();
            if consume_data_parameter(&mut parameter, 0) {
                if quote.is_none() { return true; }
                chars = parameter;
                continue;
            }
            let next = next_argument_character(&chars);
            if matches!(next, Some('(' | '{' | '['))
                || next.is_some_and(|next| next.is_ascii_alphanumeric() || matches!(next, '_' | '?' | '#' | '$' | '!' | '-' | '@' | '*'))
                || quote.is_none() && next == Some('"') { return true; }
        }
        if quote.is_none() && matches!(character, '<' | '>') && next_argument_character(&chars) == Some('(') { return true; }
        dollar = character == '$';
    }
    false
}

fn command_arguments_are_data(program: &str, tokens: &[String], state: &mut State) -> bool {
    match program.rsplit('/').next() {
        Some("echo") => true,
        Some("printf") => {
            let mut arguments = tokens.iter().enumerate().skip(1).filter(|(at, word)| {
                !redirects_one_shell_word(word)
                    && !redirects_one_shell_word(&tokens[at - 1])
                    && !(word.bytes().all(|byte| byte.is_ascii_digit()) && tokens.get(at + 1).is_some_and(|next| redirects_one_shell_word(next)))
            }).map(|(_, word)| word);
            let Some(first) = arguments.next().and_then(|word| literal_data_format(word, state)) else { return false; };
            let format = if first == "--" {
                let Some(format) = arguments.next().and_then(|word| literal_data_format(word, state)) else { return false; };
                format
            } else if first.starts_with('-') { return false; } else { first };
            !printf_changes_shell(&["--".to_string(), format])
        }
        Some("command" | "builtin" | "env") => {
            let mut at = 1;
            if program.rsplit('/').next() == Some("command") && tokens.get(at).is_some_and(|word| word == "-p") { at += 1; }
            if tokens.get(at).is_some_and(|word| word == "--") { at += 1; }
            let Some(inner) = tokens.get(at).and_then(|word| literal_data_format(word, state)) else { return false; };
            matches!(inner.as_str(), "echo" | "printf") && command_arguments_are_data(&inner, &tokens[at..], state)
        }
        _ => false,
    }
}

fn literal_data_format(token: &str, state: &mut State) -> Option<String> {
    if token.contains(['$', '`']) { return None; }
    let plain = unquoted_characters(token);
    let possible_braces = plain.contains(&'{') && plain.contains(&'}') && (plain.contains(&',') || plain.windows(2).any(|pair| pair[0] == '.' && pair[1] == '.'));
    if possible_braces || plain.first() == Some(&'~') || plain.iter().any(|character| matches!(character, '*' | '?' | '[' | '(' | ')')) { return None; }
    state.resolve_shell_word(token, 0).ok().filter(|format| !format.contains(['$', '`']))
}

fn parameter_argument_is_data(token: &str) -> bool {
    let mut chars = token.chars().peekable();
    let mut quote = None;
    let mut parameter = false;
    while let Some(character) = chars.next() {
        if character == '\\' && quote != Some('\'') { chars.next(); continue; }
        if quote == Some('\'') {
            if character == '\'' { quote = None; }
            continue;
        }
        if character == '"' { quote = if quote.is_some() { None } else { Some('"') }; continue; }
        if character == '\'' && quote.is_none() { quote = Some('\''); continue; }
        if character == '`' { return false; }
        if character != '$' { continue; }
        if !consume_data_parameter(&mut chars, 0) { return false; }
        parameter = true;
    }
    parameter && quote.is_none()
}

fn consume_data_parameter(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, depth: usize) -> bool {
    if depth >= 64 { return false; }
    let braced = chars.peek() == Some(&'{');
    if braced { chars.next(); }
    let Some(mut first) = chars.next() else { return false; };
    if braced && first == '#' && chars.peek().is_some_and(|next| next.is_ascii_alphanumeric() || *next == '_') {
        first = chars.next().unwrap();
    }
    if first.is_ascii_alphabetic() || first == '_' {
        while chars.peek().is_some_and(|next| next.is_ascii_alphanumeric() || *next == '_') { chars.next(); }
    } else if !matches!(first, '?' | '#' | '$' | '!' | '0'..='9' | '-' | '@' | '*') { return false; }
    if braced && first.is_ascii_digit() { while chars.peek().is_some_and(|next| next.is_ascii_digit()) { chars.next(); } }
    if !braced { return true; }
    if first == '!' && chars.peek() != Some(&'}') { return false; }
    if chars.peek() == Some(&'[') {
        if !first.is_ascii_alphabetic() && first != '_' { return false; }
        chars.next();
        let mut digits = 0usize;
        while chars.peek().is_some_and(|next| next.is_ascii_digit()) { chars.next(); digits += 1; }
        if digits == 0 || chars.next() != Some(']') { return false; }
    }
    if chars.peek() == Some(&'}') { chars.next(); return true; }
    if chars.peek() == Some(&':') { chars.next(); }
    if !chars.next().is_some_and(|operator| matches!(operator, '-' | '+' | '?' | '%' | '#' | '/')) { return false; }
    loop {
        match chars.next() {
            Some('}') => return true,
            Some('$') if consume_data_parameter(chars, depth + 1) => {},
            Some('\\') => { if chars.next().is_none() { return false; } },
            Some('$' | '`' | '{' | '(' | ')') | None => return false,
            Some(_) => {}
        }
    }
}

fn a_glob_can_name_a_writing_flag(program: &str, pattern: &str) -> bool {
    match program.rsplit('/').next() {
        Some("find") => {
            let Ok(pattern) = std::ffi::CString::new(pattern) else { return true; };
            ["-delete", "-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fprint0", "-fls", "-fprintf"].iter().any(|flag| {
                let flag = std::ffi::CString::new(*flag).unwrap();
                // SAFETY: both strings remain allocated and NUL-terminated for the call.
                unsafe { libc::fnmatch(pattern.as_ptr(), flag.as_ptr(), 0) == 0 }
            })
        }
        Some("file" | "date") => true,
        _ => false,
    }
}

fn unquoted_characters(token: &str) -> Vec<char> {
    let chars: Vec<char> = token.chars().collect();
    let mut out = Vec::new();
    let mut quote: Option<char> = None;
    let mut ansi = false;
    let mut dollar = false;
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        let after_dollar = std::mem::replace(&mut dollar, false);
        match quote {
            Some('\'') if ansi && c == '\\' => at += 1,
            Some('\'') if c == '\'' => quote = None,
            Some('\'') => {}
            Some(_) if c == '\\' => at += 1,
            Some(_) if c == '"' => quote = None,
            Some(_) => {}
            None if c == '\\' => { at += 1; out.push(' '); }
            None if matches!(c, '\'' | '"') => {
                ansi = c == '\'' && after_dollar;
                quote = Some(c);
                out.push(' ');
            }
            None => { dollar = c == '$'; out.push(c); },
        }
        at += 1;
    }
    out
}

fn a_brace_expansion(plain: &[char]) -> bool {
    let mut has_close = false;
    let mut comma = false;
    let mut dots = false;
    for at in (0..plain.len()).rev() {
        match plain[at] {
            '}' => { has_close = true; comma = false; dots = false; }
            ',' => comma = true,
            '.' => dots |= plain.get(at + 1) == Some(&'.'),
            '{' if has_close && (comma || dots) && (at == 0 || plain[at - 1] != '$') => return true,
            _ => {}
        }
    }
    false
}

pub(super) fn split_shell_tokens(text: &str) -> Result<Vec<String>, ()> {
    split_shell_tokens_by(text, true)
}

fn split_shell_tokens_by(text: &str, direct: bool) -> Result<Vec<String>, ()> {
    if direct && text.bytes().all(|byte| matches!(byte, b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'.' | b'/' | b':' | b'=' | b'@' | b'%' | b'+' | b',' | b'-' | b'~' | b' ' | b'\t')) {
        return Ok(text.split([' ', '\t']).filter(|word| !word.is_empty()).map(str::to_string).collect());
    }
    let chars: Vec<char> = text.chars().collect();
    let mut result = Vec::new();
    let mut word = String::new();
    let mut at = 0;
    let mut quote = None;
    let mut ansi = false;
    let mut dollar = false;
    let mut stack = Vec::new();
    let mut groups = 0usize;
    let mut bracket_test = false;
    let mut command_start = true;
    while at < chars.len() {
        let c = chars[at];
        let after_dollar = std::mem::replace(&mut dollar, false);
        if c == '\\' && (quote != Some('\'') || ansi) {
            word.push(c);
            at += 1;
            if let Some(next) = chars.get(at) { word.push(*next); }
        } else if quote == Some(c) {
            word.push(c);
            quote = None;
            ansi = false;
        } else if quote.is_some() {
            word.push(c);
        } else if matches!(c, '\'' | '"' | '`') {
            quote = Some(c);
            ansi = c == '\'' && after_dollar;
            word.push(c);
        } else if c == '(' && (word.ends_with(['$', '*', '?', '+', '@', '!']) || word.ends_with('=')) {
            stack.push(')');
            word.push(c);
        } else if c == '{' && (word.ends_with('$') || chars.get(at + 1).is_some_and(|c| !c.is_whitespace() && !matches!(c, ';' | '|' | '&' | '(' | ')' | '<' | '>'))) {
            stack.push('}');
            word.push(c);
        } else if !stack.is_empty() {
            if matches!(c, '(' | '{') { stack.push(if c == '(' { ')' } else { '}' }); }
            else if stack.last() == Some(&c) { stack.pop(); }
            word.push(c);
        } else if c == '#' && word.is_empty() {
            while at < chars.len() && chars[at] != '\n' { at += 1; }
            if at < chars.len() { at = at.saturating_sub(1); }
        } else if c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')' | '{' | '}' | '<' | '>') {
            if word == "[[" && command_start { bracket_test = true; }
            if word == "]]" && bracket_test { bracket_test = false; }
            if !bracket_test && c == '(' {
                let function = !word.is_empty()
                    && chars.get(at + 1) == Some(&')')
                    && chars[at + 2..].iter().find(|character| !character.is_whitespace()) == Some(&'{');
                if !word.is_empty() && !function { return Err(()); }
                groups = groups.checked_add(1).ok_or(())?;
            } else if !bracket_test && c == ')' {
                groups = groups.checked_sub(1).ok_or(())?;
                if chars.get(at + 1).is_some_and(|next| !next.is_whitespace() && !matches!(next, ';' | '|' | '&' | '(' | ')' | '{' | '}' | '<' | '>')) { return Err(()); }
            }
            if !word.is_empty() {
                command_start = command_start && matches!(word.as_str(), "if" | "elif" | "while" | "until" | "!" | "then" | "else" | "do");
                result.push(std::mem::take(&mut word));
            }
            if c == '\n' {
                let header_start = result.iter().rposition(|s| s == "\n").map_or(0, |at| at+1);
                let documents: Vec<usize> = (header_start..result.len()).filter(|at| matches!(result[*at].as_str(), "<<" | "<<-")).collect();
                if documents.len() > 1 || (!documents.is_empty() && text.contains('\r')) { return Err(()); }
                if let Some(mark) = documents.first().copied() {
                    let raw = result.get(mark+1).ok_or(())?;
                    let plain = super::locale_unquoted(&super::ansi_c_unquoted(raw));
                    let mut parsed = super::simple_commands(&plain, &mut super::CommandBudget::new()).ok_or(())?;
                    if parsed.len() != 1 || parsed[0].len() != 1 { return Err(()); }
                    let delimiter = parsed.pop().ok_or(())?.pop().ok_or(())?;
                    let strip_tabs = result[mark] == "<<-";
                    let body_start = at+1;
                    let mut line_start = body_start;
                    loop {
                        let line_end = (line_start..chars.len()).find(|at| chars[*at] == '\n').unwrap_or(chars.len());
                        let line: String = chars[line_start..line_end].iter().collect();
                        if (if strip_tabs { line.trim_start_matches('\t') } else { &line }) == delimiter {
                            let body: String = chars[body_start..line_start].iter().collect();
                            let body = if strip_tabs { body.lines().map(|line| line.trim_start_matches('\t')).collect::<Vec<_>>().join("\n") } else { body };
                            result.extend(["\n".to_string(), body, delimiter, "\n".to_string()]);
                            at = line_end;
                            break;
                        }
                        if line_end == chars.len() { return Err(()); }
                        line_start = line_end+1;
                    }
                    at += 1;
                    continue;
                }
            }
            if c == '\n' || !c.is_whitespace() {
                let mut operator = c.to_string();
                if matches!(c, '<' | '>' | '&' | '|') {
                    while chars.get(at + 1).is_some_and(|next| *next == c || (c == '<' && matches!(next, '>' | '&')) || (c == '|' && operator == "|" && *next == '&') || (c == '>' && matches!(next, '&' | '|'))) {
                        at += 1;
                        operator.push(chars[at]);
                    }
                }
                if operator == "<<" && chars.get(at+1) == Some(&'-') { at += 1; operator.push('-'); }
                if !bracket_test {
                    match operator.as_str() {
                        ";" | "\n" | "&&" | "||" | "|" | "|&" | "&" | "(" | "{" => command_start = true,
                        ")" | "}" => command_start = false,
                        _ => {},
                    }
                }
                result.push(operator);
            }
        } else { dollar = c == '$'; word.push(c); }
        at += 1;
    }
    if quote.is_some() || !stack.is_empty() { return Err(()); }
    if !word.is_empty() { result.push(word); }
    Ok(result)
}

fn split_shell_assignment(word: &str) -> Option<(&str, &str)> {
    let (key, value) = word.split_once('=')?;
    let plain = key.strip_suffix('+').unwrap_or(key);
    (!plain.is_empty() && !plain.starts_with(|c: char| c.is_ascii_digit()) && plain.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')).then_some((key, value))
}

fn redirects_one_shell_word(word: &str) -> bool {
    matches!(word, ">" | ">>" | ">|" | "<>" | ">&" | "<" | "<&")
}

fn shell_identifier(name: &str) -> bool {
    !name.is_empty() && !name.starts_with(|c: char| c.is_ascii_digit()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub(super) fn plain_array_assignments(text: &str) -> bool {
    if text.len() > 65536 { return false; }
    let Ok(words) = split_shell_tokens(text) else { return false; };
    !words.is_empty() && words.iter().all(|word| plain_array_value(word).is_some())
}

enum PlainArrayValue { Empty, First(String) }

fn plain_array_value(word: &str) -> Option<PlainArrayValue> {
    let (name, value) = split_shell_assignment(word)?;
    if !shell_identifier(name) || volatile_shell_binding(name)
        || name.starts_with("HIST") || matches!(name,
            "PATH" | "HOME" | "CDPATH" | "IFS" | "ENV" | "BASH_ENV" | "SHELLOPTS" | "GLOBIGNORE" | "FIGNORE" | "EXECIGNORE"
            | "PS0" | "PS1" | "PS2" | "PS3" | "PS4" | "PROMPT_COMMAND" | "INPUTRC" | "TMOUT" | "TIMEFORMAT"
            | "MAIL" | "MAILPATH" | "MAILCHECK" | "POSIXLY_CORRECT" | "UID" | "EUID" | "PPID") { return None; }
    let body = value.strip_prefix('(')?.strip_suffix(')')?;
    if body.contains("\\\n") || body.contains("\\\r\n") { return None; }
    if ["$(", "`", "<(", ">("].iter().any(|open| body.contains(open)) { return None; }
    if unquoted_characters(body).contains(&'#') { return None; }
    let words = split_shell_tokens(body).ok()?;
    let mut state = State { remaining: super::DISCOVERY_BYTES, ..State::default() };
    let mut first = None;
    for word in words {
        if unquoted_characters(&word).iter().any(|c| matches!(c, '$' | '`' | '(' | ')' | '{' | '}' | '*' | '?' | '[' | ']' | '~' | ';' | '&' | '|' | '<' | '>' | '\n')) { return None; }
        let value = state.resolve_shell_word(&word, 0).ok()?;
        if first.is_none() { first = Some(value); }
    }
    Some(first.map_or(PlainArrayValue::Empty, PlainArrayValue::First))
}

pub(super) fn binding_requires_reading(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| volatile_shell_binding(name.trim_end_matches('+').split('[').next().unwrap_or(name)))
}

fn volatile_shell_binding(name: &str) -> bool {
    name.starts_with("BASH") || name.starts_with("COMP_") || name.starts_with("READLINE_")
        || matches!(name, "_" | "PWD" | "OLDPWD" | "DIRSTACK" | "RANDOM" | "SRANDOM" | "SECONDS" | "LINENO" | "PIPESTATUS" | "GROUPS" | "FUNCNAME" | "HISTCMD" | "OPTIND" | "OPTARG" | "SHELLOPTS")
}

fn names_a_script_can_rebind(text: &str, commands: &[Vec<String>]) -> Option<Vec<&'static str>> {
    if assigns_in_a_parameter_default(text) || text.split("((").skip(1).any(|rest| arithmetic_assigns(rest.split("))").next().unwrap_or(rest))) { return None; }
    let mut names = Vec::new();
    for words in commands {
        if words.iter().any(|word| word == "=~") { names.push("BASH_REMATCH"); }
        let Some(program) = shell_program_word(words) else { continue };
        let arguments = &words[program+1..];
        match super::named(&words[program]) {
            "cd" | "pushd" | "popd" => names.extend(["PWD", "OLDPWD", "DIRSTACK"]),
            "mapfile" | "readarray" | "getopts" | "declare" | "typeset" | "local" | "readonly" | "unset" | "unalias" | "let" | "select"
                | "shift" | "set" | "alias" | "function" | "eval" | "source" | "." | "coproc" | "enable" | "hash" => return None,
            "export" if arguments.iter().any(|word| word.contains('=')) => return None,
            "printf" if printf_changes_shell(arguments) => return None,
            "wait" if arguments.iter().any(|word| word.starts_with("-p") || (word.starts_with('-') && !word.starts_with("--") && word.contains('p'))) => return None,
            _ => {},
        }
    }
    Some(names)
}

fn a_group_that_may_not_run_assigns(words: &[String], open: usize) -> bool {
    if words[open] != "{" { return false; }
    let before = words[..open].iter().rev().find(|word| !matches!(word.as_str(), "\n" | "!"));
    if !before.is_some_and(|word| matches!(word.as_str(), "&&" | "||")) { return false; }
    let mut level = 0usize;
    let mut command_start = true;
    let mut a_redirect_target = false;
    let mut assigned: Vec<&str> = Vec::new();
    for (at, word) in words.iter().enumerate().skip(open) {
        match word.as_str() {
            "{" => level += 1,
            "}" => {
                level = level.saturating_sub(1);
                if level == 0 {
                    let after = words[at + 1..].join(" ");
                    return assigned.iter().any(|name| reads_shell_name(&after, name));
                }
            },
            _ => {},
        }
        if ends_a_simple_command(word) { command_start = true; a_redirect_target = false; continue; }
        if std::mem::take(&mut a_redirect_target) { continue; }
        if a_redirect_operator(word) { a_redirect_target = true; continue; }
        if command_start && word.bytes().all(|byte| byte.is_ascii_digit()) && words.get(at + 1).is_some_and(|next| a_redirect_operator(next)) { continue; }
        if command_start && matches!(word.as_str(), "!" | "then" | "do" | "else" | "elif" | "if" | "while" | "until" | "time") { continue; }
        if command_start && let Some((name, _)) = split_shell_assignment(word) {
            if only_assignments_and_redirects_follow(&words[at + 1..]) { assigned.push(name.strip_suffix('+').unwrap_or(name)); }
            continue;
        }
        command_start = false;
    }
    true
}

fn ends_a_simple_command(word: &str) -> bool {
    matches!(word, "{" | "}" | ";" | "\n" | "&&" | "||" | "|" | "|&" | "&" | "(" | ")")
}

fn a_redirect_operator(word: &str) -> bool {
    word.contains(['<', '>']) && word.chars().all(|c| matches!(c, '<' | '>' | '&' | '|' | '-'))
}

fn only_assignments_and_redirects_follow(rest: &[String]) -> bool {
    let mut a_redirect_target = false;
    for (at, word) in rest.iter().enumerate() {
        if ends_a_simple_command(word) { return true; }
        if std::mem::take(&mut a_redirect_target) { continue; }
        if a_redirect_operator(word) { a_redirect_target = true; continue; }
        if word.bytes().all(|byte| byte.is_ascii_digit()) && rest.get(at + 1).is_some_and(|next| a_redirect_operator(next)) { continue; }
        if split_shell_assignment(word).is_none() { return false; }
    }
    true
}

fn shell_program_word(words: &[String]) -> Option<usize> {
    let mut at = 0;
    loop {
        while words.get(at).is_some_and(|word| split_shell_assignment(word).is_some()) { at += 1; }
        at += effective_command_position(&words[at.min(words.len())..]);
        let word = words.get(at)?;
        if !matches!(super::named(word), "if" | "elif" | "while" | "until") { return Some(at); }
        at += 1;
    }
}

fn assigns_in_a_parameter_default(text: &str) -> bool {
    text.split("${").skip(1).any(|rest| {
        let name = rest.trim_start_matches(['#', '!']);
        let after = name.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '_');
        let after = if after.starts_with('[') { after.split_once(']').map_or("", |(_, rest)| rest) } else { after };
        after.starts_with('=') || after.starts_with(":=")
    })
}

fn arithmetic_assigns(text: &str) -> bool {
    let bytes = text.as_bytes();
    text.contains("++") || text.contains("--") || bytes.iter().enumerate().any(|(at, byte)| {
        if *byte != b'=' { return false; }
        let before = at.checked_sub(1).map(|at| bytes[at]);
        let after = bytes.get(at+1).copied();
        if after == Some(b'=') || matches!(before, Some(b'=' | b'!')) { return false; }
        match before {
            Some(b'<' | b'>') => at >= 2 && bytes[at-2] == bytes[at-1],
            _ => true,
        }
    })
}

fn reads_an_unset_operand(text: &str) -> bool {
    text.match_indices('$').any(|(at, _)| {
        let rest = &text[at + 1..];
        let rest = rest.strip_prefix('{').unwrap_or(rest);
        let name = rest.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').next().unwrap_or_default();
        !matches!(name, "HOME" | "PWD")
    })
}

fn reads_shell_name(text: &str, name: &str) -> bool {
    if text.contains("${!") { return true; }
    ["$", "${", "${#"].iter().any(|lead| {
        let mention = format!("{lead}{name}");
        text.split(mention.as_str()).skip(1).any(|after| !after.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_'))
    })
}

impl State {
    fn spend_shell_work(&mut self, bytes: usize) -> Result<(), ()> {
        if self.work_exhausted { self.remaining = 0; return Err(()); }
        match self.remaining.checked_sub(bytes) {
            Some(remaining) => { self.remaining = remaining; Ok(()) },
            None => { self.remaining = 0; self.unreadable_run = true; self.work_exhausted = true; Err(()) },
        }
    }

    fn append_shell_text(&mut self, result: &mut String, value: &str) -> Result<(), ()> {
        self.spend_shell_work(value.len())?;
        result.push_str(value);
        Ok(())
    }

    fn append_shell_character(&mut self, result: &mut String, character: char) -> Result<(), ()> {
        self.spend_shell_work(character.len_utf8())?;
        result.push(character);
        Ok(())
    }

    fn joined_positional(&mut self) -> Result<String, ()> {
        let length = self.positional.iter().try_fold(self.positional.len().saturating_sub(1), |length, value| length.checked_add(value.len())).ok_or(())?;
        self.spend_shell_work(length)?;
        Ok(self.positional.join(" "))
    }

    fn replaced_shell_value(&mut self, value: String, from: &str, to: &str) -> Result<String, ()> {
        self.spend_shell_work(value.len().saturating_mul(2))?;
        if !value.contains(from) { return Ok(value); }
        let length = value.len().checked_sub(from.len()).and_then(|length| length.checked_add(to.len())).ok_or(())?;
        self.spend_shell_work(length)?;
        Ok(value.replacen(from, to, 1))
    }

    fn matches_within_work(&mut self, pattern: &str, value: &str, steps: &mut usize) -> Result<bool, ()> {
        let before = *steps;
        let result = shell_pattern_matches(pattern, value, steps);
        if result.is_err() { self.unreadable_run = true; self.work_exhausted = true; }
        self.spend_shell_work(before - *steps)?;
        result
    }

    fn capture_shell_scope(&mut self) -> Result<ShellScopeSnapshot, ()> {
        let maps = [&self.values, &self.references, &self.aliases, &self.functions];
        let bytes = maps.iter().flat_map(|map| map.iter()).map(|(key,value)| key.len()+value.len()+2*std::mem::size_of::<String>()).sum::<usize>()
            + self.unset.iter().chain(self.positional.iter()).map(|value| value.len()+std::mem::size_of::<String>()).sum::<usize>()
            + self.ifs.as_ref().map_or(0, String::len);
        self.spend_shell_work(bytes)?;
        Ok(ShellScopeSnapshot { values: self.values.clone(), references: self.references.clone(), unset: self.unset.clone(), aliases: self.aliases.clone(), functions: self.functions.clone(), positional: self.positional.clone(), ifs: self.ifs.clone() })
    }

    fn restore_shell_scope(&mut self, scope: ShellScopeSnapshot) {
        self.values = scope.values;
        self.references = scope.references;
        self.unset = scope.unset;
        self.aliases = scope.aliases;
        self.functions = scope.functions;
        self.positional = scope.positional;
        self.ifs = scope.ifs;
    }

    fn shell_scope_matches(&self, scope: &ShellScopeSnapshot) -> bool {
        self.values == scope.values && self.references == scope.references && self.unset == scope.unset
            && self.aliases == scope.aliases && self.functions == scope.functions
            && self.positional == scope.positional && self.ifs == scope.ifs
    }

    fn read_child_shell_script(&mut self, text: &str, depth: usize) -> Result<String, ()> {
        if self.shell_layers >= super::SHELL_IN_A_SHELL_DEPTH { return Err(()); }
        let scope = self.capture_shell_scope()?;
        self.values.clear();
        self.references.clear();
        self.unset.clear();
        self.aliases.clear();
        self.functions.clear();
        self.positional = vec!["$UNKNOWN".to_string()];
        self.ifs = None;
        self.shell_layers += 1;
        let result = self.resolve_shell_script(text, depth);
        self.shell_layers -= 1;
        self.restore_shell_scope(scope);
        result
    }

    fn read_substitution_scope(&mut self, text: &str, depth: usize) -> Result<(String, Option<String>), ()> {
        let file_bytes = self.files.iter().map(|(key,value)| key.len()+value.len()+2*std::mem::size_of::<String>()).sum();
        self.spend_shell_work(file_bytes)?;
        let files = self.files.clone();
        let effects = std::mem::take(&mut self.effects);
        let scope = self.capture_shell_scope()?;
        let output = self.literal_text_output(text, depth).ok();
        self.restore_shell_scope(scope);
        self.files = files;
        self.effects = effects;
        let scope = self.capture_shell_scope()?;
        let script = self.resolve_shell_script(text, depth);
        self.restore_shell_scope(scope);
        Ok((script?, output))
    }

    fn stdin_goes_to_a_shell(&self, header: &str) -> Result<bool, ()> {
        if header.contains(['$', '`']) { return Err(()); }
        let mut parsed = super::simple_commands(header,&mut super::CommandBudget::new()).ok_or(())?;
        if parsed.len() != 1 { return Err(()); }
        let words = parsed.pop().ok_or(())?;
        let first = words.iter().position(|s| split_shell_assignment(s).is_none()).ok_or(())?;
        let effective = first+effective_command_position(&words[first..]);
        let program = words.get(effective).ok_or(())?;
        if program.contains(char::is_whitespace) || program.contains(['<', '>'])
            || self.aliases.contains_key(&words[first]) || self.functions.contains_key(&words[first])
            || self.aliases.contains_key(program) || self.functions.contains_key(program) { return Err(()); }
        Ok(super::reads_commands_from_text(super::named(program)))
    }

    fn read_input_without_binding_changes(&mut self, text: &str, depth: usize) -> Result<String, ()> {
        let scope = self.capture_shell_scope()?;
        let result = self.resolve_shell_word(text, depth);
        let unchanged = self.shell_scope_matches(&scope);
        self.restore_shell_scope(scope);
        if !unchanged { self.unreadable_run = true; return Err(()); }
        result
    }

    fn set_known_shell_value(&mut self, name: &str, mut value: String) -> Result<(), ()> {
        let append = name.ends_with('+');
        let mut target = name.strip_suffix('+').unwrap_or(name).to_string();
        let mut follows = 0;
        while let Some(next) = self.references.get(&target) {
            follows += 1;
            if follows > 16 { return Err(()); }
            target = next.clone();
        }
        if !shell_identifier(&target) || volatile_shell_binding(&target) { return Err(()); }
        if append {
            let previous_len = self.values.get(&target).map(String::len).or_else(|| self.unset.contains(&target).then_some(0)).ok_or(())?;
            self.spend_shell_work(previous_len.saturating_add(value.len()))?;
            let previous = self.values.get(&target).cloned().unwrap_or_default();
            value = previous + &value;
        }
        if target == "IFS" { self.ifs = Some(value.clone()); }
        self.unset.remove(&target);
        self.unknown_names.remove(&target);
        self.values.insert(target,value);
        Ok(())
    }

    fn expand_parameter_word(&mut self, expression: &str, depth: usize) -> Result<String, ()> {
        if depth > 16 { return Err(()); }
        if expression == "@" || expression == "*" { return self.joined_positional(); }
        if let Some(indirect) = expression.strip_prefix('!') {
            let name = self.values.get(indirect).ok_or(())?;
            return self.values.get(name).cloned().ok_or(());
        }
        let end = expression.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(expression.len());
        let mut name = expression[..end].to_string();
        let mut follows = 0;
        while let Some(target) = self.references.get(&name) {
            follows += 1;
            if follows > 16 { return Err(()); }
            name = target.clone();
        }
        let operation = &expression[end..];
        let value = self.values.get(&name).cloned();
        if value.is_none() && !self.unset.contains(&name) { return Err(()); }
        if operation.is_empty() { return Ok(value.unwrap_or_default()); }
        for op in [":-", ":=", ":+", "-", "+"] {
            if let Some(argument) = operation.strip_prefix(op) {
                let present = value.as_ref().is_some_and(|s| !s.is_empty() || !op.starts_with(':'));
                if op.ends_with('+') { return if present { self.resolve_shell_word(argument, depth + 1) } else { Ok(String::new()) }; }
                if present { return Ok(value.unwrap()); }
                let expanded = self.resolve_shell_word(argument, depth + 1)?;
                if op == ":=" { self.set_known_shell_value(&name, expanded.clone())?; }
                return Ok(expanded);
            }
        }
        let value = value.ok_or(())?;
        if operation == ",," { return Ok(value.to_lowercase()); }
        if operation == "^^" { return Ok(value.to_uppercase()); }
        if let Some(index) = operation.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            return (self.read_arithmetic_index(index)? == 0).then_some(value).ok_or(());
        }
        if let Some(offset) = operation.strip_prefix(':') {
            let (start, length) = offset.split_once(':').map_or((offset, None), |(a,b)| (a,Some(b)));
            let start = self.read_arithmetic_index(start)?;
            let length = length.map(|s| self.read_arithmetic_index(s)).transpose()?.unwrap_or(value.chars().count());
            return Ok(value.chars().skip(start).take(length).collect());
        }
        if let Some(rest) = operation.strip_prefix('/') {
            let (from, to) = rest.split_once('/').ok_or(())?;
            return self.replaced_shell_value(value, from, to);
        }
        for op in ["##", "#", "%%", "%"] {
            if let Some(pattern) = operation.strip_prefix(op) {
                self.spend_shell_work(value.len().saturating_add(1).saturating_mul(std::mem::size_of::<usize>()))?;
                let mut ends: Vec<usize> = value.char_indices().map(|(at,_)| at).chain(std::iter::once(value.len())).collect();
                if (op.starts_with('#') && op.len() == 2) || (op.starts_with('%') && op.len() == 1) { ends.reverse(); }
                let mut steps = MOST_PATTERN_STEPS;
                for at in ends {
                    let (candidate, remaining) = if op.starts_with('#') { (&value[..at], &value[at..]) } else { (&value[at..], &value[..at]) };
                    if self.matches_within_work(pattern, candidate, &mut steps)? { return Ok(remaining.to_string()); }
                }
                return Ok(value);
            }
        }
        Err(())
    }

    fn read_arithmetic_index(&mut self, text: &str) -> Result<usize, ()> {
        self.read_arithmetic_within_work(text, 0)
    }

    fn read_arithmetic_within_work(&mut self, text: &str, depth: usize) -> Result<usize, ()> {
        if depth >= 64 { self.work_exhausted = true; self.unreadable_run = true; return Err(()); }
        self.spend_shell_work(text.len())?;
        let text = text.trim().strip_prefix("$((").and_then(|s| s.strip_suffix("))")).unwrap_or(text).trim();
        if let Ok(value) = text.parse() { return Ok(value); }
        for op in ['+', '-'] {
            if let Some((a,b)) = text.split_once(op) {
                let a = self.read_arithmetic_within_work(a, depth + 1)?;
                let b = self.read_arithmetic_within_work(b, depth + 1)?;
                return if op == '+' { a.checked_add(b) } else { a.checked_sub(b) }.ok_or(());
            }
        }
        self.values.get(text).ok_or(())?.parse().map_err(|_| ())
    }

    fn forget_shell_value(&mut self, name: &str) -> Result<(), ()> {
        if self.unreadable_run || name.ends_with('+') || !shell_identifier(name) || volatile_shell_binding(name) || self.references.contains_key(name) || self.references.values().any(|target| target == name) { return Err(()); }
        self.values.remove(name);
        self.unset.remove(name);
        self.unknown_names.insert(name.to_string());
        Ok(())
    }

    fn loop_names(&mut self, words: &[String], at: usize, depth: usize) -> Result<(Vec<String>, usize), ()> {
        let mut next = at + 1;
        let mut names = Vec::new();
        if words[at] == "for" {
            let name = words.get(next).ok_or(())?;
            if !shell_identifier(name) || volatile_shell_binding(name) || self.references.contains_key(name) { return Err(()); }
            names.push(name.clone());
            next += 1;
            if words.get(next).is_some_and(|word| word == "in") {
                next += 1;
                while next < words.len() && !matches!(words[next].as_str(), ";" | "\n") {
                    if redirects_one_shell_word(&words[next]) || matches!(words[next].as_str(), "|" | "|&" | "&" | "&&" | "||" | "(" | ")" | "{" | "}") { return Err(()); }
                    let _ = self.resolve_shell_word(&words[next], depth+1);
                    if self.unreadable_run { return Err(()); }
                    next += 1;
                }
            }
        } else {
            next += 1;
            while next < words.len() && !matches!(words[next].as_str(), ";" | "\n") {
                let word = &words[next];
                if word != "-r" {
                    if !shell_identifier(word) || volatile_shell_binding(word) || self.references.contains_key(word) { return Err(()); }
                    names.push(word.clone());
                }
                next += 1;
            }
            if names.is_empty() { names.push("REPLY".to_string()); }
        }
        while words.get(next).is_some_and(|word| matches!(word.as_str(), ";" | "\n")) { next += 1; }
        if words.get(next).is_none_or(|word| word != "do") { return Err(()); }
        Ok((names, next + 1))
    }

    fn read_possible_bindings(&mut self, first: &str, written: &str, args: &[String], depth: usize) -> Result<Option<String>, ()> {
        let alias = (written == first).then(|| self.aliases.get(first).cloned()).flatten();
        let function = self.functions.get(first).cloned();
        if alias.is_none() && function.is_none() { return Ok(None); }
        if self.ifs.as_ref().is_some_and(|s| !s.is_empty()) && args.iter().any(|s| s.contains('$')) { return Err(()); }
        let scope = self.capture_shell_scope()?;
        let arguments = args.iter().map(|s| self.resolve_shell_word(s,depth+1)).collect::<Result<Vec<_>,_>>();
        let changed = !self.shell_scope_matches(&scope);
        self.restore_shell_scope(scope);
        if changed { return Err(()); }
        let arguments = arguments?;
        let mut original = vec![first.to_string()];
        original.extend(arguments.clone());
        let mut scripts = Vec::new();
        let name = super::named(first);
        if super::programs_a_pattern_names().any(|program| program == name) || name.starts_with("mkfs.") {
            scripts.push(render_resolved_programs(&original,self)?);
        }
        if let Some(alias) = alias {
            let scope = self.capture_shell_scope()?;
            let quoted = arguments.iter().map(|s| format!("'{}'",s.replace('\'',"'\\''"))).collect::<Vec<_>>().join(" ");
            let result = self.resolve_shell_script(&format!("{alias} {quoted}"),depth+1);
            let changed = !self.shell_scope_matches(&scope);
            self.restore_shell_scope(scope);
            if changed { return Err(()); }
            scripts.push(result?);
        }
        if let Some(body) = function {
            let scope = self.capture_shell_scope()?;
            self.positional = arguments;
            let result = self.resolve_shell_script(&body,depth+1);
            self.positional = scope.positional.clone();
            let changed = !self.shell_scope_matches(&scope);
            self.restore_shell_scope(scope);
            if changed { return Err(()); }
            scripts.push(result?);
        }
        Ok(Some(scripts.join(" ; ")))
    }

    fn literal_text_output(&mut self, text: &str, depth: usize) -> Result<String, ()> {
        let raw = split_shell_tokens(text)?;
        if self.ifs.as_ref().is_some_and(|s| !s.is_empty()) && raw.iter().any(|s| s.contains('$') && !one_quoted_shell_word(s)) { return Err(()); }
        if raw.iter().any(|s| matches!(s.as_str(), ";" | "\n" | "|" | "|&" | "&" | "&&" | "||" | "<" | ">" | ">>" | "<<" | "<<-" | "<<<" | "(" | ")" | "{" | "}")) { return Err(()); }
        let mut words = Vec::new();
        for raw in raw { words.push(self.resolve_shell_word(&raw, depth + 1)?); }
        let program = words.first().ok_or(())?;
        if self.aliases.contains_key(program) || self.functions.contains_key(program) { return Err(()); }
        match program.as_str() {
            "echo" if !words.get(1).is_some_and(|s| s.starts_with('-')) && !words[1..].iter().any(|s| s.contains('\\')) => Ok(format!("{}\n", words[1..].join(" "))),
            "printf" => {
                let format = words.get(1).ok_or(())?;
                let mut result = String::new();
                let mut argument = 2;
                loop {
                    let before = argument;
                    let mut chars = format.chars();
                    while let Some(c) = chars.next() {
                        let piece = match c {
                            '%' => match chars.next() {
                                Some('s') => { let value = words.get(argument).cloned().unwrap_or_default(); if argument < words.len() { argument += 1; } value },
                                Some('%') => "%".to_string(),
                                _ => return Err(()),
                            },
                            '\\' => match chars.next() { Some('n') => "\n".to_string(), Some('t') => "\t".to_string(), Some('\\') => "\\".to_string(), _ => return Err(()) },
                            other => other.to_string(),
                        };
                        self.spend_shell_work(piece.len()+1)?;
                        result.push_str(&piece);
                    }
                    if argument == before || argument == words.len() { break; }
                }
                Ok(result)
            }
            _ => Err(()),
        }
    }

    fn resolve_target_word(&mut self, raw: &str, depth: usize, target: bool) -> Result<String, ()> {
        let mut supplied = Vec::new();
        if target {
            for (at, _) in raw.match_indices('$') {
                let rest = raw[at + 1..].strip_prefix('{').unwrap_or(&raw[at + 1..]);
                let name = rest.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_').next().unwrap_or_default();
                if name.is_empty() || self.values.contains_key(name) || self.unset.contains(name) || self.unknown_names.contains(name) { continue; }
                if let Some(value) = super::super::run::known_tool_environment_value(name) {
                    self.values.insert(name.to_string(), value);
                    supplied.push(name.to_string());
                }
            }
        }
        let resolved = self.resolve_shell_word(raw, depth);
        for name in supplied { self.values.remove(&name); }
        resolved
    }

    fn resolve_shell_word(&mut self, raw: &str, depth: usize) -> Result<String, ()> {
        if depth > 16 { return Err(()); }
        self.spend_shell_work(raw.len())?;
        let prepared = super::locale_unquoted(&super::ansi_c_unquoted(raw));
        let chars: Vec<char> = prepared.chars().collect();
        let mut at = 0;
        let mut quote = None;
        let mut result = String::new();
        let mut unknown = false;
        while at < chars.len() {
            let c = chars[at];
            if quote == Some('\'') {
                if c == '\'' { quote = None; } else { self.append_shell_character(&mut result, c)?; }
            } else if c == '\\' {
                at += 1;
                if let Some(next) = chars.get(at) && *next != '\n' {
                    if quote == Some('"') && !matches!(*next, '$' | '`' | '"' | '\\') { self.append_shell_character(&mut result, '\\')?; }
                    self.append_shell_character(&mut result, *next)?;
                }
            } else if matches!(c, '\'' | '"') && (quote.is_none() || quote == Some(c)) {
                quote = if quote.is_some() { None } else { Some(c) };
            } else if c == '$' && chars.get(at + 1) == Some(&'{') {
                let start = at + 2;
                at = start;
                let mut nesting = 1;
                while at < chars.len() && nesting > 0 {
                    if chars[at] == '{' { nesting += 1; } else if chars[at] == '}' { nesting -= 1; }
                    if nesting > 0 { at += 1; }
                }
                if nesting > 0 { return Err(()); }
                let expression = chars[start..at].iter().collect::<String>();
                match self.expand_parameter_word(&expression, depth+1) {
                    Ok(value) => self.append_shell_text(&mut result, &value)?,
                    Err(()) => {
                        unknown = true;
                        if expression.contains(['$', '`', '[']) || expression.contains("@P") || expression.starts_with(char::is_whitespace) || expression.starts_with('|') { self.unreadable_run = true; }
                    },
                }
            } else if c == '$' && chars.get(at + 1) == Some(&'(') {
                let start = at + 2;
                at = start;
                let mut nesting = 1;
                let mut inner_quote = None;
                while at < chars.len() && nesting > 0 {
                    let next = chars[at];
                    if inner_quote == Some(next) { inner_quote = None; }
                    else if inner_quote.is_none() {
                        if matches!(next, '\'' | '"') { inner_quote = Some(next); }
                        else if next == '(' { nesting += 1; }
                        else if next == ')' { nesting -= 1; }
                    }
                    if nesting > 0 { at += 1; }
                }
                if nesting > 0 { return Err(()); }
                let inner: String = chars[start..at].iter().collect();
                if inner.starts_with('(') && inner.ends_with(')') {
                    match self.read_arithmetic_index(&inner[1..inner.len()-1]) {
                        Ok(value) => self.append_shell_text(&mut result, &value.to_string())?,
                        Err(()) => { unknown = true; if arithmetic_assigns(inner.strip_prefix('(').and_then(|held| held.strip_suffix(')')).unwrap_or(&inner)) || inner.contains(['`', '[']) || inner.contains("$(") { self.unreadable_run = true; } },
                    }
                }
                else {
                    match self.read_substitution_scope(&inner, depth+1) {
                        Ok((effect, output)) => {
                            self.effects.push(effect);
                            if let Some(value) = output { self.append_shell_text(&mut result, value.trim_end_matches('\n'))?; } else { unknown = true; }
                        },
                        Err(()) => { self.unreadable_run = true; return Err(()); },
                    }
                }
            } else if c == '`' {
                let start = at + 1;
                at = start;
                while at < chars.len() && chars[at] != '`' { at += 1; }
                if at == chars.len() { return Err(()); }
                let inner = chars[start..at].iter().collect::<String>();
                match self.read_substitution_scope(&inner, depth+1) {
                    Ok((effect, output)) => {
                        self.effects.push(effect);
                        if let Some(value) = output { self.append_shell_text(&mut result, value.trim_end_matches('\n'))?; } else { unknown = true; }
                    },
                    Err(()) => { self.unreadable_run = true; return Err(()); },
                }
            } else if c == '$' {
                let start = at + 1;
                at = start;
                if chars.get(at) == Some(&'@') || chars.get(at) == Some(&'*') {
                    let positional = self.joined_positional()?;
                    self.append_shell_text(&mut result, &positional)?;
                } else {
                    while at < chars.len() && (chars[at].is_ascii_alphanumeric() || chars[at] == '_') { at += 1; }
                    if at == start { self.append_shell_character(&mut result, '$')?; at = start.saturating_sub(1); }
                    else {
                        match self.expand_parameter_word(&chars[start..at].iter().collect::<String>(), depth+1) {
                            Ok(value) => self.append_shell_text(&mut result, &value)?,
                            Err(()) => unknown = true,
                        }
                        at -= 1;
                    }
                }
            } else { self.append_shell_character(&mut result, c)?; }
            at += 1;
        }
        if quote.is_some() { return Err(()); }
        if unknown { Err(()) } else { Ok(result) }
    }

    fn read_executed_values(&mut self, words: &mut [String], at: usize, depth: usize, out: &mut Vec<String>) -> Result<(), ()> {
        let Some(program) = words.get(at).map(|s| super::named(s).to_string()) else { return Ok(()); };
        let options: Vec<&str> = super::command_options(true).filter(|(name, _)| *name == program).flat_map(|(_, options)| options.iter().copied()).collect();
        for index in at+1..words.len() {
            let Some(option) = options.iter().find(|option| words[index] == **option || (option.starts_with('-') && words[index].starts_with(&format!("{option}=")))) else { continue; };
            let inline = words[index].strip_prefix(&format!("{option}=")).map(str::to_string);
            let value_at = if inline.is_some() { index } else { index+1 };
            let mut value = inline.unwrap_or_else(|| words.get(value_at).cloned().unwrap_or_default());
            if value.is_empty() { return Err(()); }
            if let Some((key, inner)) = value.split_once('=')
                && key.contains('.') { value = inner.to_string(); }
            if *option == "--config-env" { value = self.values.get(&value).cloned().ok_or(())?; }
            let value = value.trim_start_matches(['!', ':']);
            out.push(self.read_child_shell_script(value, depth+1)?);
            if value_at == index { words[index] = format!("{option}=true"); }
            else { words[value_at] = "true".to_string(); }
        }
        Ok(())
    }

    fn read_double_bracket_test(&mut self, words: &[String], start: usize, depth: usize) -> Result<usize, ()> {
        let close = start + words[start..].iter().position(|s| s == "]]").ok_or(())?;
        if words.get(close+1).is_some_and(|s| !matches!(s.as_str(), ";" | "\n" | "&&" | "||")) { return Err(()); }
        let inside = &words[start+1..close];
        for (at, word) in inside.iter().enumerate() {
            match word.as_str() {
                "&&" | "||" | "(" | ")" | "\n" | "!" => {},
                "<" | ">" if inside.get(at+1).is_none_or(|next| next != "(") => {},
                "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge" => {
                    for operand in [at.checked_sub(1).and_then(|before| inside.get(before)), inside.get(at+1)] {
                        let value = self.resolve_shell_word(operand.ok_or(())?, depth+1)?;
                        value.trim().strip_prefix('-').unwrap_or(value.trim()).parse::<u64>().map_err(|_| ())?;
                    }
                },
                word if word.starts_with([';', '|', '&', '<', '>']) => return Err(()),
                word if word.contains('`') || word.contains("$(") => { self.resolve_shell_word(word, depth+1)?; },
                _ => {},
            }
        }
        if self.unreadable_run { return Err(()); }
        Ok(close+1)
    }

    fn resolve_shell_script(&mut self, text: &str, depth: usize) -> Result<String, ()> {
        if depth > 16 { return Err(()); }
        self.spend_shell_work(text.len())?;
        let mut words = split_shell_tokens(text)?;
        let (mut redirect_arguments, stdin_sources, redirect_descriptors) = if text.contains(['<', '>']) {
            self.spend_shell_work(words.len().checked_mul(std::mem::size_of::<usize>() + 3 * std::mem::size_of::<bool>()).ok_or(())?)?;
            redirect_argument_roles(text, &words).filter(|roles| roles.exact_descriptor_adjacency)
                .map(|roles| (Some(roles.arguments), Some(roles.stdin_sources), Some(roles.descriptors)))
                .unwrap_or((None, None, None))
        } else { (None, None, None) };
        let branching = words.iter().any(|s| matches!(s.as_str(), "&&" | "||"));
        if branching {
            let skeleton = without_quoted_document_bodies(&words);
            let text = skeleton.as_str();
            let flattened = super::simple_commands(text, &mut super::CommandBudget::new()).ok_or(())?;
            let rebinds_any = flattened.iter().any(|command| {
                command.iter().any(|s| matches!(s.as_str(), "eval" | "source"))
                    || shell_program_word(command).and_then(|at| command.get(at)).is_some_and(|program| matches!(super::named(program), "alias" | "function" | "eval" | "source" | "." | "export" | "declare" | "typeset" | "local" | "readonly"))
            }) || words.windows(3).any(|s| s == ["(", ")", "{"]);
            let rebound = if rebinds_any { None } else { names_a_script_can_rebind(text, &flattened) };
            let reads_a_rebound_name = rebound.is_none_or(|names| names.iter().any(|name| reads_shell_name(text, name)));
            if reads_a_rebound_name || !self.aliases.is_empty() || !self.functions.is_empty() { return Err(()); }
        }
        let mut out = Vec::new();
        let mut at = 0;
        let mut loops: Vec<(ShellScopeSnapshot, bool)> = Vec::new();
        while at < words.len() {
            if matches!(words[at].as_str(), ";" | "\n" | "&&" | "||" | "|" | "|&" | "&") { at += 1; continue; }
            if matches!(words[at].as_str(), "(" | "{") {
                if a_group_that_may_not_run_assigns(&words, at) { return Err(()); }
                let (group, after) = self.read_command_group(&words, at, depth)?;
                out.push(group);
                if words.get(after).is_some_and(|word| matches!(word.as_str(), "|" | "|&")) { out.push(PIPE.to_string()); }
                at = after;
                continue;
            }
            if words[at] == "for" || (words[at] == "while" && words.get(at+1).is_some_and(|word| word == "read")) {
                if loops.len() >= 16 { return Err(()); }
                let (names, body) = self.loop_names(&words, at, depth)?;
                for name in &names {
                    self.values.remove(name);
                    self.unset.remove(name);
                    self.unknown_names.insert(name.clone());
                }
                loops.push((self.capture_shell_scope()?, true));
                self.files.clear();
                at = body;
                continue;
            }
            if words[at] == "while" {
                if text.contains(['$', '`']) || !words.get(at+1).is_some_and(|word| matches!(word.as_str(), "[" | "test")) || loops.len() >= 16 { return Err(()); }
                loops.push((self.capture_shell_scope()?, false));
                self.files.clear();
                at += 1;
                continue;
            }
            if words[at] == "do" {
                let (_, body) = loops.last_mut().ok_or(())?;
                if *body { return Err(()); }
                *body = true;
                at += 1;
                continue;
            }
            if words[at] == "done" {
                let (scope, body) = loops.pop().ok_or(())?;
                if !body || !self.shell_scope_matches(&scope) { return Err(()); }
                at += 1;
                while words.get(at).is_some_and(|word| !matches!(word.as_str(), ";" | "\n" | "&" | "|" | "|&" | "&&" | "||")) {
                    let operator = if words[at].bytes().all(|byte| byte.is_ascii_digit()) { at+1 } else { at };
                    if !words.get(operator).is_some_and(|word| redirects_one_shell_word(word)) || words.get(operator+1).is_none() { return Err(()); }
                    let target = &words[operator+1];
                    if !(words[operator].ends_with('&') && target.bytes().all(|byte| byte.is_ascii_digit())) {
                        match self.resolve_shell_word(target, depth+1) {
                            Ok(path) if path == "/dev/null" => {},
                            Ok(_) => return Err(()),
                            Err(()) => { self.destructive_unread = true; return Err(()); }
                        }
                    }
                    at = operator + 2;
                }
                self.files.clear();
                continue;
            }
            let test_start = if words[at] == "!" && words.get(at+1).is_some_and(|s| s == "[[") { at+1 } else { at };
            if words[test_start] == "[[" {
                at = self.read_double_bracket_test(&words, test_start, depth)?;
                continue;
            }
            let function_start = if words.get(at + 1).is_some_and(|s| s == "(") && words.get(at + 2).is_some_and(|s| s == ")") && words.get(at + 3).is_some_and(|s| s == "{") {
                Some((words[at].clone(), at + 4))
            } else if words[at] == "function" && words.get(at + 2).is_some_and(|s| s == "{") {
                Some((words[at + 1].clone(), at + 3))
            } else { None };
            if let Some((function, start)) = function_start {
                let mut end = start;
                let mut level = 1;
                while end < words.len() && level > 0 {
                    if words[end] == "{" { level += 1; } else if words[end] == "}" { level -= 1; }
                    if level > 0 { end += 1; }
                }
                if level > 0 || words.get(end+1).is_some_and(|s| matches!(s.as_str(), "|" | "|&" | "&")) || (at > 0 && matches!(words[at-1].as_str(), "|" | "|&")) { return Err(()); }
                self.functions.insert(function, words[start..end].join(" "));
                at = end + 1;
                continue;
            }
            let start = at;
            while at < words.len() && (!matches!(words[at].as_str(), ";" | "\n" | "&&" | "||" | "|" | "|&" | "&")
                || words[at] == "&" && redirect_arguments.as_ref().is_some_and(|roles| roles.get(at) == Some(&false))) { at += 1; }
            let mut end = at;
            let piped_before = start > 0 && matches!(words[start-1].as_str(), "|" | "|&");
            let piped_after = words.get(end).is_some_and(|s| matches!(s.as_str(), "|" | "|&"));
            let background = words.get(end).is_some_and(|s| s == "&");
            if piped_before || piped_after || background {
                let scope = self.capture_shell_scope()?;
                let previous_stdin = self.stdin_is_nonterminal;
                self.stdin_is_nonterminal |= piped_before;
                let component_text = joined_shell_tokens(words[start..end].iter().enumerate().map(|(index, word)| (word.as_str(), redirect_descriptors.as_ref().and_then(|roles| roles.get(start + index)).copied().unwrap_or(false))));
                let component = self.resolve_shell_script(&component_text, depth+1);
                self.stdin_is_nonterminal = previous_stdin;
                let changed = !self.shell_scope_matches(&scope);
                self.restore_shell_scope(scope);
                if piped_before && !piped_after && !background && changed { return Err(()); }
                out.push(component?);
                if piped_after { out.push(PIPE.to_string()); }
                continue;
            }
            if let Some(mark) = words[start..end].iter().position(|s| matches!(s.as_str(), "<<" | "<<-")) {
                let mark = start + mark;
                let delimiter = self.resolve_shell_word(words.get(mark+1).ok_or(())?, depth+1)?;
                if at >= words.len() || words[at] != "\n" { return Err(()); }
                at += 1;
                let body_start = at;
                while at < words.len() && words[at] != delimiter { at += 1; }
                if at == words.len() { return Err(()); }
                let mut body = words[body_start..at].join(" ").replace(" \n ", "\n");
                let header = joined_shell_tokens((start..end).filter(|index| *index != mark && *index != mark + 1
                    && !(index.checked_add(1) == Some(mark) && redirect_descriptors.as_ref().and_then(|roles| roles.get(*index)).copied().unwrap_or(false)))
                    .map(|index| (words[index].as_str(), redirect_descriptors.as_ref().and_then(|roles| roles.get(index)).copied().unwrap_or(false))));
                let reads_script = self.stdin_goes_to_a_shell(&header)?;
                if !words[mark+1].contains(['\'', '"', '\\']) {
                    let quoted_body = format!("\"{}\"", body.replace('"', "\\\""));
                    match self.read_input_without_binding_changes(&quoted_body,depth+1) {
                        Ok(expanded) => body = expanded,
                        Err(()) if reads_script => return Err(()),
                        Err(()) => {},
                    }
                }
                let previous_stdin = self.stdin_is_nonterminal;
                self.stdin_is_nonterminal |= stdin_sources.as_ref().and_then(|roles| roles.get(mark)).copied().unwrap_or(false);
                let read_header = self.resolve_shell_script(&header, depth+1);
                self.stdin_is_nonterminal = previous_stdin;
                out.push(read_header?);
                if reads_script {
                    let script = self.read_child_shell_script(&body, depth+1)?;
                    out.push(started_in(&directories_a_header_starts_in(&header), script));
                }
                at += 1;
                continue;
            }
            if let Some(mark) = words[start..end].iter().position(|s| s == "<<<") {
                let mark = start + mark;
                if mark + 1 >= end { return Err(()); }
                let body = self.read_input_without_binding_changes(&words[mark+1], depth+1)?;
                let header = joined_shell_tokens((start..end).filter(|index| *index != mark && *index != mark + 1
                    && !(index.checked_add(1) == Some(mark) && redirect_descriptors.as_ref().and_then(|roles| roles.get(*index)).copied().unwrap_or(false)))
                    .map(|index| (words[index].as_str(), redirect_descriptors.as_ref().and_then(|roles| roles.get(index)).copied().unwrap_or(false))));
                let reads_script = self.stdin_goes_to_a_shell(&header)?;
                let previous_stdin = self.stdin_is_nonterminal;
                self.stdin_is_nonterminal |= stdin_sources.as_ref().and_then(|roles| roles.get(mark)).copied().unwrap_or(false);
                let read_header = self.resolve_shell_script(&header, depth+1);
                self.stdin_is_nonterminal = previous_stdin;
                out.push(read_header?);
                if reads_script {
                    let script = self.read_child_shell_script(&body, depth+1)?;
                    out.push(started_in(&directories_a_header_starts_in(&header), script));
                }
                continue;
            }
            let mut command = start;
            while command < end && split_shell_assignment(&words[command]).is_some() { command += 1; }
            let mut leading = command;
            while leading < end {
                let operator = if !words[leading].is_empty() && words[leading].bytes().all(|byte| byte.is_ascii_digit()) { leading+1 } else { leading };
                if operator >= end || !redirects_one_shell_word(&words[operator]) { break; }
                if operator+1 >= end { return Err(()); }
                leading = operator+2;
            }
            if leading > command && leading < end {
                words[command..end].rotate_left(leading-command);
                if let Some(arguments) = redirect_arguments.as_mut() {
                    arguments[command..end].rotate_left(leading-command);
                }
                while command < end && split_shell_assignment(&words[command]).is_some() { command += 1; }
            }
            if command == end {
                for raw in &words[start..end] {
                    let (name, value) = split_shell_assignment(raw).ok_or(())?;
                    if name.ends_with('+') && value.starts_with('(') { return Err(()); }
                    if branching {
                        let _ = self.resolve_shell_word(value, depth+1);
                        self.forget_shell_value(name)?;
                        continue;
                    }
                    let value = if value.starts_with('(') {
                        self.spend_shell_work(value.len().saturating_mul(2))?;
                        match plain_array_value(raw) {
                            Some(PlainArrayValue::First(value)) => Ok(value),
                            Some(PlainArrayValue::Empty) if self.references.contains_key(name) => return Err(()),
                            Some(PlainArrayValue::Empty) => {
                                self.values.remove(name);
                                self.unknown_names.remove(name);
                                self.unset.insert(name.to_string());
                                continue;
                            }
                            None => Err(()),
                        }
                    } else { self.resolve_shell_word(value, depth+1) };
                    match value {
                        Ok(value) => self.set_known_shell_value(name,value)?,
                        Err(()) => self.forget_shell_value(name)?,
                    }
                }
                continue;
            }
            if words[start..command].iter().any(|word| binding_requires_reading(word)) { return Err(()); }
            let first = self.resolve_shell_word(&words[command], depth + 1)?;
            if command > start && (self.aliases.contains_key(&first) || self.functions.contains_key(&first)
                || matches!(first.as_str(), "eval" | "source" | "." | "alias" | "export" | "declare" | "set" | "shopt" | "unset")) { return Err(()); }
            if let Some(script) = self.read_possible_bindings(&first,&words[command],&words[command+1..end],depth+1)? {
                out.push(script);
                continue;
            }
            if first == "unset" {
                for raw in &words[command+1..end] {
                    let key = self.resolve_shell_word(raw,depth+1)?;
                    if !shell_identifier(&key) || volatile_shell_binding(&key) || self.functions.contains_key(&key) || self.references.contains_key(&key) { return Err(()); }
                    self.values.remove(&key);
                    self.unset.insert(key.clone());
                    if key == "IFS" { self.ifs = None; }
                }
                continue;
            }
            if first == "alias" {
                for raw in &words[command+1..end] {
                    let (name, value) = split_shell_assignment(raw).ok_or(())?;
                    let value = self.resolve_shell_word(value, depth+1)?;
                    self.aliases.insert(name.to_string(), value);
                }
                continue;
            }
            if first == "export" {
                for raw in &words[command+1..end] {
                    let (key, value) = split_shell_assignment(raw).ok_or(())?;
                    let value = self.resolve_shell_word(value, depth+1)?;
                    self.set_known_shell_value(key,value)?;
                    let full = self.expand_parameter_word(key.trim_end_matches('+'), depth+1)?;
                    out.push(self.read_child_shell_script(&full, depth+1)?);
                }
                continue;
            }
            if first == "declare" && !words.get(command+1).is_some_and(|s| s == "-n") { return Err(()); }
            if first == "declare" && words.get(command+1).is_some_and(|s| s == "-n") {
                let (name, target) = split_shell_assignment(words.get(command+2).ok_or(())?).ok_or(())?;
                let target = self.resolve_shell_word(target, depth+1)?;
                if !shell_identifier(name) || !shell_identifier(&target) || volatile_shell_binding(name) || volatile_shell_binding(&target) || command+3 != end { return Err(()); }
                self.references.insert(name.to_string(), target);
                continue;
            }
            if first == "set" && words.get(command+1).is_some_and(|s| s == "--") {
                self.positional = words[command+2..end].iter().map(|s| self.resolve_shell_word(s, depth+1)).collect::<Result<_,_>>()?;
                continue;
            }
            if matches!(first.as_str(), "set" | "shift" | "enable" | "hash" | "let" | "fc" | "bind" | "history" | "coproc" | "compgen" | "complete" | "compopt") { return Err(()); }
            if matches!(first.as_str(), "shopt") { continue; }
            if matches!(first.as_str(), "source" | ".") {
                let path = self.resolve_shell_word(words.get(command+1).ok_or(())?, depth+1)?;
                let body = self.files.get(path.trim_start_matches("./")).cloned().ok_or(())?;
                out.push(self.resolve_shell_script(&body, depth+1)?);
                continue;
            }
            if let Some(mark) = words[command..end].iter().position(|s| matches!(s.as_str(), ">" | ">>"))
                && matches!(first.as_str(), "echo" | "printf") {
                let mark = command + mark;
                match self.resolve_shell_word(words.get(mark+1).ok_or(())?, depth+1) {
                    Ok(path) => {
                        let key = path.trim_start_matches("./").to_string();
                        match self.literal_text_output(&words[command..mark].join(" "), depth+1) {
                            Ok(body) if words[mark] == ">>" => {
                                if let Some(known) = self.files.get_mut(&key) { known.push_str(&body); }
                            },
                            Ok(body) => { self.files.insert(key, body); },
                            Err(()) => { self.files.remove(&key); },
                        }
                    },
                    Err(()) => self.files.clear(),
                }
            }
            let data_arguments = command_arguments_are_data(&first, &words[command..end], self);
            let mut static_interpreter = depth == 0 && super::a_powershell(super::named(&first))
                && self.aliases.is_empty() && self.functions.is_empty()
                && words[command..end].iter().all(|word| !word.contains(['$', '`', '\\']) && !argument_requires_reading(word));
            let mut projection_roles = if static_interpreter {
                self.spend_shell_work((end-command).checked_mul(std::mem::size_of::<bool>()).ok_or(())?)?;
                redirect_arguments.as_ref().and_then(|roles| roles.get(command..end)).map(<[bool]>::to_vec)
            } else { None };
            let mut resolved = Vec::new();
            for (position,raw) in words[command..end].iter().enumerate() {
                if position > 0 && data_arguments && !redirects_one_shell_word(&words[command + position - 1]) && parameter_argument_is_data(raw) {
                    self.spend_shell_work(raw.len())?;
                    resolved.push("literal".to_string());
                    continue;
                }
                let value = if position == 0 { Ok(first.clone()) } else { self.resolve_target_word(raw, depth + 1, an_unread_value_picks_what_it_destroys(super::named(&first), &words[command..end], &[position])) };
                match value {
                    Ok(value) => {
                        if raw.contains(['$', '`']) && self.ifs.is_none() && value.contains([' ', '\t', '\n']) && !one_quoted_shell_word(raw) {
                            let whole = one_unquoted_parameter(raw) || (raw.starts_with("$(") && raw.ends_with(')')) || (raw.starts_with('`') && raw.ends_with('`'));
                            if !whole { return Err(()); }
                            resolved.extend(value.split([' ', '\t', '\n']).filter(|part| !part.is_empty()).map(str::to_string));
                        } else if raw.contains('$') && self.ifs.as_ref().is_some_and(|s| !s.is_empty()) && !one_quoted_shell_word(raw) {
                            if !one_unquoted_parameter(raw) { return Err(()); }
                            resolved.extend(value.split(|c| self.ifs.as_ref().unwrap().contains(c)).filter(|s| !s.is_empty()).map(str::to_string));
                        } else { resolved.push(value); }
                    }
                    Err(()) => {
                        let unread_words = &words[command..end];
                        self.spend_shell_work(unread_words.iter().try_fold(0usize, |size, word| size.checked_add(word.len() + std::mem::size_of::<String>())).ok_or(())?)?;
                        let mut partial = unread_words.to_vec();
                        partial[0] = first.clone();
                        if read_environment_splits(&partial).is_err() { self.destructive_unread = true; }
                        let fallback = parameter_fallbacks(raw, self)?;
                        if fallback != *raw && let Ok(value) = self.resolve_shell_word(&fallback, depth + 1) {
                            resolved.push(value);
                            continue;
                        }
                        let program = super::named(&first);
                        let reads_a_forgotten_name = self.unknown_names.iter().any(|name| reads_shell_name(raw, name));
                        let a_write_target = position > 0 && redirects_one_shell_word(&words[command+position-1]) && words[command+position-1] != "<";
                        if a_write_target && reads_a_forgotten_name { self.destructive_unread = true; return Err(()); }
                        let a_redirect_target = position > 0 && redirects_one_shell_word(&words[command+position-1]);
                        let unread_destructive_target = !a_redirect_target && reads_an_unset_operand(raw) && an_unread_value_picks_what_it_destroys(program, &words[command..end], &[position]);
                        if (JUDGED_BY_ITS_ARGUMENTS.contains(&program) || program.starts_with("mkfs")) && (reads_a_forgotten_name || unread_destructive_target) {
                            if an_unread_value_picks_what_it_destroys(program, &words[command..end], &[position]) { self.destructive_unread = true; }
                            return Err(());
                        }
                        if position > 0 && redirects_one_shell_word(&words[command+position-1]) && let Ok(target) = self.unread_write_target(raw, depth+1) {
                            resolved.push(target);
                        } else {
                            if resolved.is_empty() || super::WORDS_A_COMMAND_FOLLOWS.contains(&first.as_str()) { return Err(()); }
                            resolved.push(raw.clone());
                        }
                    }
                }
            }
            if resolved.len() != end-command { static_interpreter = false; projection_roles = None; }
            match read_environment_splits(&resolved) {
                Ok(Some(expanded)) => { resolved = expanded; static_interpreter = false; projection_roles = None; },
                Ok(None) => {},
                Err(()) => { self.destructive_unread = true; return Err(()); }
            }
            let effective = effective_command_position(&resolved);
            if resolved.get(effective).is_some_and(|program| super::a_powershell(super::named(program))) {
                self.spend_shell_work(words[command..end].iter().try_fold(0usize, |work, word| work.checked_add(word.len())).ok_or(())?)?;
                if words[command..end].iter().any(|word| argument_has_interpreter_positional_carrier(word)) {
                    let raw_arguments = &words[(command+effective+1).min(end)..end];
                    let interpreter_arguments = super::powershell_interpreter_arguments(raw_arguments);
                    let numbered = interpreter_arguments.iter().any(|word| argument_has_numbered_positional_carrier(word));
                    if interpreter_arguments.iter().any(|word| super::a_powershell_command_option(word)) { self.destructive_unread = true; }
                    if interpreter_arguments.iter().any(|word| super::a_powershell_command_option(word))
                        || (numbered || interpreter_arguments.iter().any(|word| argument_has_aggregate_positional_carrier(word)))
                        && (if numbered { self.positional.as_slice() } else { super::powershell_interpreter_arguments(&self.positional) }).iter().any(|word| super::a_powershell_encoded_option(word) || super::a_powershell_command_option(word)) {
                        self.hidden_interpreter_code = true;
                    }
                    return Err(());
                }
            }
            if effective != 0 { static_interpreter = false; projection_roles = None; }
            if let Some(program) = resolved.get(effective).map(|s| super::named(s))
                && (matches!(program, "if" | "elif" | "for" | "while" | "until" | "case" | "select" | "read" | "readarray" | "mapfile" | "getopts" | "trap" | "unset" | "unalias" | "export" | "readonly" | "typeset" | "local" | "declare" | "shift" | "enable" | "hash" | "let" | "fc" | "bind" | "history" | "coproc" | "compgen" | "complete" | "compopt")
                    || (program == "printf" && printf_changes_shell(&resolved[effective+1..]))) { return Err(()); }
            if resolved.get(effective).is_some_and(|s| super::WRITES_ITS_OPERANDS.contains(&super::named(s)))
                && resolved[effective+1..].iter().any(|s| s.contains(char::is_whitespace)) {
                let program = super::named(&resolved[effective]);
                if super::writes_device_operands(program,resolved[effective+1..].iter().map(String::as_str)) { return Ok("dd of=/dev/disk".to_string()); }
                for word in &mut resolved[effective+1..] {
                    if word.contains(char::is_whitespace) {
                        if let Some((key,_)) = word.split_once('=') { *word = format!("{key}=file"); }
                        else if word.starts_with("-t") { *word = "-tfile".to_string(); }
                        else { *word = "file".to_string(); }
                    }
                }
            }
            if command > start && resolved.get(effective).is_some_and(|s| matches!(s.as_str(), "eval" | "source" | ".")) { return Err(()); }
            let before_executed_values = if static_interpreter {
                let work = resolved.iter().try_fold(0usize, |work, word| work.checked_add(word.len() + std::mem::size_of::<String>())).ok_or(())?;
                self.spend_shell_work(work)?;
                Some(resolved.clone())
            } else { None };
            if !resolved.get(effective).is_some_and(|program| super::a_powershell(super::named(program))) {
                self.read_executed_values(&mut resolved, effective, depth, &mut out)?;
            }
            if before_executed_values.is_some_and(|before| before != resolved) { static_interpreter = false; projection_roles = None; }
            let moved: Vec<String> = wrapper_directories(&resolved).into_iter().map(str::to_string).collect();
            if effective > 0 && resolved.get(effective).is_some_and(|s| matches!(s.as_str(), "eval" | "source" | ".") || super::a_shell(super::named(s))) {
                if resolved[..effective].iter().any(|s| matches!(s.as_str(), "sudo" | "su")) { out.push("sudo true".to_string()); }
                resolved.drain(..effective);
            }
            if resolved.first().is_some_and(|s| matches!(s.as_str(), "source" | ".")) {
                let path = resolved.get(1).ok_or(())?;
                let body = self.files.get(path.trim_start_matches("./")).cloned().ok_or(())?;
                out.push(self.resolve_shell_script(&body, depth+1)?);
                continue;
            }
            if resolved.first().is_some_and(|s| s == "find")
                && let Some(exec) = resolved.iter().position(|s| matches!(s.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir")) {
                    let last = resolved[exec+1..].iter().rposition(|s| matches!(s.as_str(), ";" | "+")).map_or(resolved.len(), |at| exec + 1 + at);
                    let argv = resolved[exec+1..last].iter().map(|s| format!("'{}'", s.replace('\'', "'\\''"))).collect::<Vec<_>>().join(" ");
                    out.push(self.read_child_shell_script(&argv, depth+1)?);
                    continue;
                }
            let powershell = resolved.first().is_some_and(|s| super::a_powershell(super::named(s)));
            if powershell {
                let mut source_arguments = resolved.iter().enumerate().skip(1)
                    .filter(|(index, _)| projection_roles.as_ref().filter(|roles| roles.len() == resolved.len()).is_none_or(|roles| roles[*index]))
                    .map(|(_, word)| word)
                    .skip_while(|word| super::powershell_zero_argument_option(word));
                let stdin_source = match source_arguments.next() {
                    Some(word) if super::a_powershell_option_for(word, &["file"], "f") => source_arguments.next().is_some_and(|source| source == "-"),
                    Some(word) => word == "-",
                    None => self.stdin_is_nonterminal || stdin_sources.as_ref().and_then(|roles| roles.get(start..end)).is_some_and(|roles| roles.iter().any(|source| *source)),
                };
                if stdin_source { self.hidden_interpreter_code = true; return Err(()); }
            }
            let projected = if powershell {
                if let Some(roles) = projection_roles.filter(|roles| roles.len() == resolved.len()) {
                    let work = resolved.iter().zip(&roles).filter(|(_, keep)| **keep).try_fold(0usize, |work, (word, _)| work.checked_add(word.len() + std::mem::size_of::<String>() + std::mem::size_of::<usize>())).ok_or(())?;
                    self.spend_shell_work(work)?;
                    let indices = roles.iter().enumerate().filter_map(|(at, keep)| keep.then_some(at)).collect::<Vec<_>>();
                    let view = indices.iter().map(|at| resolved[*at].clone()).collect::<Vec<_>>();
                    if !view.is_empty() && view.first() == resolved.first()
                        && super::powershell_interpreter_arguments(&view[1..]).len() < view.len()-1
                    { Some((view, indices)) } else { None }
                } else { None }
            } else { None };
            let interpreter_words = projected.as_ref().map_or(resolved.as_slice(), |(view, _)| view.as_slice());
            let interpreter_arguments = if powershell {
                if projected.is_some() || (static_interpreter && !text.contains(['<', '>'])) {
                    super::powershell_interpreter_arguments(&interpreter_words[1..])
                } else { &interpreter_words[1..] }
            } else { &[] };
            if powershell && legacy_powershell_command_text_requires_review(super::named(&resolved[0]), interpreter_arguments) {
                self.hidden_interpreter_code = true;
                return Err(());
            }
            let encoded_scope = if powershell && static_interpreter && !text.contains(['<', '>', '$', '`']) { super::powershell_interpreter_options(interpreter_arguments) } else { interpreter_arguments };
            if powershell && encoded_scope.iter().any(|s| super::a_powershell_encoded_option(s)) {
                self.hidden_interpreter_code = true;
                return Err(());
            }
            if (powershell || resolved.first().is_some_and(|s| super::a_shell(super::named(s))))
                && let Some(c) = match powershell {
                    true => interpreter_arguments.iter().position(|s| super::a_powershell_command_option(s)).map(|at| at + 1),
                    false => resolved.iter().position(|s| s == "-c" || (s.starts_with('-') && !s.starts_with("--") && s[1..].contains('c'))),
                } {
                    let script_at = match &projected {
                        Some((_, indices)) => *indices.get(c+1).ok_or(())?,
                        None => c+1,
                    };
                    let body = resolved.get(script_at).ok_or(())?;
                    if powershell && body == "-" { self.hidden_interpreter_code = true; return Err(()); }
                    let script = if powershell { self.read_powershell_script(&resolved[script_at..].join(" "), depth+1)? } else { self.read_child_shell_script(body, depth+1)? };
                    out.push(started_in(&moved, script));
                    continue;
                }
            if resolved.first().is_some_and(|s| matches!(s.as_str(), "eval")) || (resolved.first().is_some_and(|s| s == "builtin") && resolved.get(1).is_some_and(|s| s == "eval")) {
                let skip = if resolved[0] == "builtin" { 2 } else { 1 };
                out.push(self.resolve_shell_script(&resolved[skip..].join(" "), depth+1)?);
                continue;
            }
            if resolved.first().is_some_and(|s| s == "env") && resolved.get(1).is_some_and(|s| s == "-S") {
                if resolved.get(2).is_some_and(|word| word.contains(['$', '`', '\\'])) { return Err(()); }
                out.push(self.read_child_shell_script(&resolved[2..].join(" "), depth+1)?);
                continue;
            }
            if !matches!(first.as_str(), "echo" | "printf") { self.files.clear(); }
            let prefixes = words[start..command].join(" ");
            end = resolved.len();
            if end > 0 {
                if matches!(first.as_str(), "echo" | "printf" | "grep" | "rg") && super::runs_none_of_its_words(&first, &resolved[1..], true) {
                    for at in 1..resolved.len() {
                        let a_write_target = redirects_one_shell_word(&resolved[at-1]) && super::climbs_out_of_an_unread_value(resolved[at].trim_matches(['\'', '"']));
                        if resolved[at].contains(['$', '`', ';']) && !a_write_target { resolved[at] = "literal".to_string(); }
                    }
                }
                let command = render_resolved_programs(&resolved, self)?;
                out.push(if prefixes.is_empty() { command } else { format!("{prefixes} {command}") });
            }
        }
        if self.unreadable_run || !loops.is_empty() { return Err(()); }
        out.append(&mut self.effects);
        let mut result = String::new();
        let mut joiner = None;
        for part in &out {
            if part == PIPE {
                if joiner.is_some() { joiner = Some(" | "); }
                continue;
            }
            result.push_str(joiner.unwrap_or_default());
            result.push_str(part);
            joiner = Some(" ; ");
        }
        self.spend_shell_work(result.len())?;
        Ok(result)
    }
}

impl State {
    fn unread_write_target(&mut self, raw: &str, depth: usize) -> Result<String, ()> {
        if super::climbs_out_of_an_unread_value(raw.trim_matches(['\'', '"'])) { return Err(()); }
        self.files.clear();
        let fallback = parameter_fallbacks(raw, self)?;
        if fallback != raw && let Ok(target) = self.resolve_shell_word(&fallback, depth) { return Ok(target); }
        Ok("file".to_string())
    }

    fn read_powershell_script(&mut self, text: &str, depth: usize) -> Result<String, ()> {
        self.spend_shell_work(text.len())?;
        if text == "-" { self.hidden_interpreter_code = true; return Err(()); }
        let previous_destructive = self.destructive_unread;
        self.destructive_unread = true;
        let tokens = split_shell_tokens(text)?;
        if tokens.iter().any(|word| word == "|&") { return Err(()); }
        let mut output = Vec::new();
        for command in tokens.split(|word| matches!(word.as_str(), ";" | "\n" | "|" | "&&" | "||")) {
            if command.is_empty() { continue; }
            let program = command[0].to_ascii_lowercase();
            if program.contains(['`', '$', '&', '\\', '\'', '"', '(', ')', '{', '}']) {
                if let Ok(read) = self.read_child_shell_script(&command.join(" "), depth+1)
                    && super::scan_with_program_reading(&read, &read, false).is_some_and(|found| found.tier == super::Tier::HardBlocked) {
                        output.push(read);
                        continue;
                    }
                return Err(());
            }
            if command.iter().any(|word| word.starts_with(['\u{2013}', '\u{2014}', '\u{2015}']) || word.contains(['{', '}', '[', ']']))
                || matches!(program.as_str(), "iex" | "invoke-expression" | "invoke-command" | "start-process") { return Err(()); }
            if matches!(program.as_str(), "stop-computer" | "restart-computer") {
                output.push("reboot".to_string());
                continue;
            }
            if !matches!(program.as_str(), "remove-item" | "ri" | "rd" | "del" | "erase" | "clear-disk" | "format-volume" | "remove-partition") {
                output.push(self.read_child_shell_script(&command.join(" "), depth+1)?);
                continue;
            }
            if command.iter().any(|word| word.contains(['`', '&', '|', '<', '>', '(', ')', '{', '}', '[', ']', ',', '@', '=']) || word.contains('$') && !matches!(word.as_str(), "$HOME" | "$env:USERPROFILE")) { return Err(()); }
            let words = command.iter().map(|word| word.strip_prefix('\'').and_then(|inner| inner.strip_suffix('\''))
                .or_else(|| word.strip_prefix('"').and_then(|inner| inner.strip_suffix('"'))).unwrap_or(word)).collect::<Vec<_>>();
            if command.iter().any(|word| matches!(word.as_str(), "--" | "--%")) { return Err(()); }
            let mut preview = false;
            let mut preview_at = 1;
            while preview_at < command.len() {
                let raw = &command[preview_at];
                if raw.eq_ignore_ascii_case("-whatif") { preview = true; }
                else if let Some(option) = raw.strip_prefix('-') {
                    let option = option.to_ascii_lowercase();
                    let switch = !option.is_empty() && "recurse".starts_with(&option)
                        || option.len() >= 2 && "force".starts_with(&option)
                        || matches!(option.as_str(), "removedata" | "removeoem" | "full" | "confirm");
                    if !switch { preview_at += 1; }
                }
                preview_at += 1;
            }
            if preview {
                output.push("true".to_string());
                continue;
            }
            if matches!(program.as_str(), "clear-disk" | "format-volume" | "remove-partition") {
                output.push("mkfs /dev/disk".to_string());
                continue;
            }
            let mut recursive = false;
            let mut paths = Vec::new();
            let mut at = 1;
            while at < words.len() {
                let word = words[at];
                if let Some(option) = word.strip_prefix('-') {
                    let option = option.to_ascii_lowercase();
                    if !option.is_empty() && "recurse".starts_with(&option) { recursive = true; }
                    else if option.len() >= 2 && "force".starts_with(&option) {}
                    else if matches!(option.as_str(), "path" | "literalpath") {
                        at += 1;
                        paths.push(*words.get(at).ok_or(())?);
                    } else { return Err(()); }
                } else { paths.push(word); }
                at += 1;
            }
            if paths.is_empty() { return Err(()); }
            if recursive {
                for path in paths {
                    let checked_path = path.strip_prefix("./").filter(|rest| rest.split(['/', '\\']).any(|part| !part.is_empty())).unwrap_or(path);
                    if checked_path.split(['/', '\\']).any(|part| matches!(part, "." | "..")) { return Err(()); }
                    let drive = path.strip_suffix('*').unwrap_or(path).as_bytes();
                    let drive_root = drive.len() == 3 && drive[0].is_ascii_alphabetic() && drive[1] == b':' && matches!(drive[2], b'/' | b'\\');
                    if drive_root || matches!(path, "/" | "/*" | "\\" | "\\*") { output.push("rm -rf /".to_string()); }
                    else if matches!(path, "~" | "~/" | "~/*" | "$HOME" | "$HOME/" | "$HOME/*" | "$env:USERPROFILE") { output.push("rm -rf ~".to_string()); }
                    else if path.contains(['*', '?', '\\', '$', '\'', '"']) || path.contains(char::is_whitespace) { return Err(()); }
                    else { output.push(format!("rm -r {path}")); }
                }
            }
            output.push("true".to_string());
        }
        self.destructive_unread = previous_destructive;
        Ok(output.join(" ; "))
    }

    fn read_command_group(&mut self, words: &[String], open: usize, depth: usize) -> Result<(String, usize), ()> {
        let subshell = words[open] == "(";
        if subshell && words.get(open+1).is_some_and(|word| word == "(") { return Err(()); }
        let (opening, closing) = if subshell { ("(", ")") } else { ("{", "}") };
        let mut level = 0;
        let mut close = open;
        loop {
            let word = words.get(close).ok_or(())?;
            if word == opening { level += 1; }
            else if word == closing { level -= 1; if level == 0 { break; } }
            close += 1;
        }
        let mut after = close + 1;
        while after < words.len() && !matches!(words[after].as_str(), ";" | "\n" | "&&" | "||" | "|" | "|&" | "&") { after += 1; }
        let piped = (open > 0 && matches!(words[open-1].as_str(), "|" | "|&")) || words.get(after).is_some_and(|s| matches!(s.as_str(), "|" | "|&" | "&"));
        let mut redirects = String::new();
        let mut position = close + 1;
        while position < after {
            let operator = if words[position].bytes().all(|byte| byte.is_ascii_digit()) { position+1 } else { position };
            if operator+1 >= after || !redirects_one_shell_word(&words[operator]) { return Err(()); }
            let raw = &words[operator+1];
            let target = match self.resolve_shell_word(raw, depth+1) {
                Ok(target) => target,
                Err(()) if words[operator] != "<" && self.unknown_names.iter().any(|name| reads_shell_name(raw, name)) => { self.destructive_unread = true; return Err(()); }
                Err(()) => self.unread_write_target(raw, depth+1)?,
            };
            if words[operator] != "<" { self.files.clear(); }
            redirects.push_str(&format!(" {}{} {}", words[position..operator].concat(), words[operator], quoted_shell_word(&target)));
            position = operator + 2;
        }
        let inner = words[open+1..close].join(" ");
        if inner.trim().is_empty() { return Err(()); }
        let scope = if subshell || piped { Some(self.capture_shell_scope()?) } else { None };
        let read = self.resolve_shell_script(&inner, depth+1);
        if let Some(scope) = scope { self.restore_shell_scope(scope); }
        let read = read?;
        if read.trim().is_empty() { return Err(()); }
        let group = if subshell { format!("( {read} ){redirects}") } else { format!("{{ {read} ; }}{redirects}") };
        Ok((group, after))
    }
}

fn without_quoted_document_bodies(words: &[String]) -> String {
    let mut kept: Vec<&str> = Vec::with_capacity(words.len());
    let mut at = 0;
    while at < words.len() {
        kept.push(&words[at]);
        if matches!(words[at].as_str(), "<<" | "<<-") && words.get(at+1).is_some_and(|delimiter| delimiter.contains(['\'', '"', '\\'])) {
            let mut line_end = at + 1;
            while line_end < words.len() && words[line_end] != "\n" { kept.push(&words[line_end]); line_end += 1; }
            if line_end + 2 < words.len() {
                kept.push("\n");
                at = line_end + 2;
                continue;
            }
            at = line_end;
            continue;
        }
        at += 1;
    }
    kept.join(" ")
}

fn parameter_fallbacks(raw: &str, state: &mut State) -> Result<String, ()> {
    state.spend_shell_work(raw.len().checked_mul(2).ok_or(())?)?;
    let mut stack = Vec::new();
    let mut closes = HashMap::new();
    for (at, character) in raw.char_indices() {
        match character {
            '{' => {
                if stack.len() >= 64 { state.work_exhausted = true; return Err(()); }
                state.spend_shell_work(4 * std::mem::size_of::<usize>())?;
                stack.push(at);
            }
            '}' => if let Some(open) = stack.pop() { closes.insert(open, at); },
            _ => {}
        }
    }
    let mut result = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(open) = rest.find("${") {
        result.push_str(&rest[..open]);
        let opening = raw.len() - rest.len() + open + 1;
        let inner = &rest[open + 2..];
        let after = inner.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '_');
        let value = [":-", ":=", ":+", "-", "=", "+"].into_iter().find_map(|operator| after.strip_prefix(operator)).filter(|_| after != inner);
        let close = value.and_then(|value| closes.get(&opening).map(|close| (value, close - (raw.len() - value.len()))));
        match close {
            Some((value, close)) => { result.push_str(&value[..close]); rest = &value[close + 1..]; }
            None => { result.push_str("${"); rest = inner; }
        }
    }
    result.push_str(rest);
    Ok(result)
}

fn quoted_shell_word(word: &str) -> String {
    if word.is_empty() || word.contains(char::is_whitespace) || word.contains([';', '&', '|', '(', ')', '{', '}', '<', '>', '\'', '"', '$', '`', '\\']) {
        format!("'{}'", word.replace('\'', "'\\''"))
    } else { word.to_string() }
}

fn directories_a_header_starts_in(header: &str) -> Vec<String> {
    super::simple_commands(header, &mut super::CommandBudget::new()).unwrap_or_default().first().map_or_else(Vec::new, |words| {
        let first = words.iter().position(|word| split_shell_assignment(word).is_none()).unwrap_or(words.len());
        wrapper_directories(&words[first..]).into_iter().map(str::to_string).collect()
    })
}

fn started_in(directories: &[String], script: String) -> String {
    if directories.is_empty() { return script; }
    let moves = directories.iter().map(|directory| format!("cd {}", if directory.is_empty() { String::new() } else { quoted_shell_word(directory) })).collect::<Vec<_>>().join(" ; ");
    format!("( {moves} ; {script} )")
}

fn render_resolved_programs(words: &[String], state: &mut State) -> Result<String, ()> {
    let mut result = match read_environment_splits(words) {
        Ok(Some(expanded)) => expanded,
        Ok(None) => words.to_vec(),
        Err(()) => { state.destructive_unread = true; return Err(()); }
    };
    let mut command = true;
    let mut wrapper = String::new();
    let mut an_option_value = false;
    let mut a_directory_follows = false;
    for word in &mut result {
        if !command || split_shell_assignment(word).is_some() { continue; }
        let a_value = std::mem::take(&mut an_option_value);
        if a_value || word.starts_with('-') && !wrapper.is_empty() {
            if word.contains('$') || word.contains('`') { return Err(()); }
            let a_directory = std::mem::take(&mut a_directory_follows);
            let projected = if a_value { option_value_as_data("", word, a_directory) }
                else if let Some((key, value)) = an_attached_option_value(&wrapper, word) { option_value_as_data(&key, value, a_wrapper_option_names_a_directory(&wrapper, key.trim_end_matches('='))) }
                else if word_needs_a_placeholder(word) { None }
                else {
                    an_option_value = a_wrapper_option_takes_the_next_word(&wrapper, word);
                    a_directory_follows = an_option_value && a_wrapper_option_names_a_directory(&wrapper, word);
                    Some(word.clone())
                };
            if let Some(projected) = projected { *word = projected; continue; }
        }
        if !word.starts_with('-') && word.contains('/') && word.contains(char::is_whitespace) {
            let leaf = super::named(word).to_string();
            if !leaf.contains(char::is_whitespace) { *word = leaf; }
        }
        if word.contains('$') || word.contains('`') || word.contains(char::is_whitespace) { return Err(()); }
        if word != "[" && word.contains(['*', '?', '[', '{', '(']) {
            let name = super::named(word);
            let mut possibilities = Vec::new();
            let expanded = shell_brace_candidates(name, state)?;
            let mut steps = MOST_PATTERN_STEPS;
            for program in super::programs_a_pattern_names() {
                state.spend_shell_work(name.len())?;
                let mut matched = false;
                for name in &expanded {
                    if state.matches_within_work(name, program, &mut steps)? { matched = true; break; }
                }
                if matched { possibilities.push(program); }
            }
            if possibilities.len() == 1 { *word = possibilities[0].to_string(); }
            else { return Err(()); }
        }
        command = super::WORDS_A_COMMAND_FOLLOWS.contains(&super::named(word)) || word.starts_with('-') || split_shell_assignment(word).is_some() || super::a_count_or_a_duration(word);
        if super::WORDS_A_COMMAND_FOLLOWS.contains(&super::named(word)) { wrapper = super::named(word).to_string(); }
    }
    Ok(result.iter().map(|word| {
        if word.contains(char::is_whitespace) || word.contains([';', '&', '|', '(', ')', '{', '}']) {
            format!("'{}'", word.replace('\'', "'\\''"))
        } else { word.clone() }
    }).collect::<Vec<_>>().join(" "))
}

const MOST_PATTERN_STEPS: usize = 20_000;

fn shell_pattern_matches(pattern: &str, value: &str, steps: &mut usize) -> Result<bool, ()> {
    let work = pattern.len().checked_mul(5).and_then(|work| work.checked_add(value.len())).and_then(|work| work.checked_add(1)).ok_or(())?;
    *steps = steps.checked_sub(work).ok_or(())?;
    let pattern = pattern.replace("[[=", "[").replace("=]]", "]").replace("[[.", "[").replace(".]]", "]");
    if let Some(start) = pattern.find(['?', '*', '+', '@', '!']).filter(|at| pattern.as_bytes().get(*at+1) == Some(&b'('))
        && let Some(close) = pattern[start+2..].find(')') {
            let close = start+2+close;
            let prefix = &pattern[..start];
            let suffix = &pattern[close+1..];
            let alternatives: Vec<&str> = pattern[start+2..close].split('|').collect();
            if !value.starts_with(prefix) || !value.ends_with(suffix) || value.len() < prefix.len()+suffix.len() { return Ok(false); }
            let middle = &value[prefix.len()..value.len()-suffix.len()];
            let any = |text: &str, steps: &mut usize| -> Result<bool, ()> {
                for alternative in &alternatives {
                    if shell_pattern_matches(alternative, text, steps)? { return Ok(true); }
                }
                Ok(false)
            };
            return match pattern.as_bytes()[start] {
                b'@' => any(middle, steps),
                b'?' => Ok(middle.is_empty() || any(middle, steps)?),
                b'!' => Ok(!any(middle, steps)?),
                b'*' | b'+' => {
                    let mut reached = vec![false; middle.len()+1];
                    reached[0] = true;
                    for at in 0..middle.len() {
                        *steps = steps.checked_sub(1).ok_or(())?;
                        if !reached[at] || !middle.is_char_boundary(at) { continue; }
                        for end in at+1..=middle.len() {
                            *steps = steps.checked_sub(1).ok_or(())?;
                            if middle.is_char_boundary(end) && any(&middle[at..end], steps)? { reached[end] = true; }
                        }
                    }
                    Ok(reached[middle.len()] && (pattern.as_bytes()[start] == b'*' || !middle.is_empty()))
                }
                _ => Ok(false),
            };
        }
    Ok(super::glob_as_regex(&pattern).is_some_and(|re| re.is_match(value)))
}

fn shell_brace_candidates(word: &str, state: &mut State) -> Result<Vec<String>, ()> {
    if let Some(start) = word.find('{')
        && let Some(close) = word[start..].find('}') {
            let close = start + close;
            let inner = &word[start+1..close];
            if let Some((first, last)) = inner.split_once("..") {
                if first.len() == 1 && last.len() == 1 && first.is_ascii() && last.is_ascii() {
                    let (first, last) = (first.as_bytes()[0], last.as_bytes()[0]);
                    if first <= last {
                        let count = usize::from(last - first) + 1;
                        let length = start.checked_add(1).and_then(|length| length.checked_add(word.len() - close - 1)).ok_or(())?;
                        let work = length.checked_add(std::mem::size_of::<String>()).and_then(|length| length.checked_mul(count)).ok_or(())?;
                        state.spend_shell_work(work)?;
                        return Ok((first..=last).map(|c| format!("{}{}{}", &word[..start], c as char, &word[close+1..])).collect());
                    }
                }
                return Err(());
            }
        }
    super::braces_within_work(word, 0, &mut state.remaining).ok_or(()).inspect_err(|_| {
        state.unreadable_run = true;
        state.work_exhausted = true;
    })
}


pub(super) fn read_environment_splits(words: &[String]) -> Result<Option<Vec<String>>, ()> {
    let mut work = super::DISCOVERY_BYTES;
    expand_environment_splits(words, 0, &mut work)
}

fn environment_split_option(option: &str) -> Option<(&str, Option<&str>)> {
    let (name, value) = option.split_once('=').map_or((option, None), |(name, value)| (name, Some(value)));
    if name.starts_with("--s") && "--split-string".starts_with(name) { return Some(("", value)); }
    let flags = option.strip_prefix('-').filter(|flags| !flags.starts_with('-'))?;
    let at = flags.find('S')?;
    if !flags[..at].chars().all(|letter| "i0v".contains(letter)) { return None; }
    let value = &flags[at+1..];
    Some((&option[..at+1], (!value.is_empty()).then_some(value)))
}

fn environment_option_takes_value(option: &str) -> bool {
    if option.contains('=') { return false; }
    if option.starts_with("--") {
        return option.len() > 2 && ["--unset", "--chdir", "--argv0", "--file"].iter().any(|name| name.starts_with(option));
    }
    let Some(flags) = option.strip_prefix('-') else { return false; };
    let mut letters = flags.chars().skip_while(|letter| "i0v".contains(*letter));
    matches!(letters.next(), Some('u' | 'C' | 'a' | 'f')) && letters.next().is_none()
}

fn plain_environment_words(value: &str, work: &mut usize) -> Result<Vec<String>, ()> {
    *work = work.checked_sub(value.len()).ok_or(())?;
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut present = false;
    for letter in value.chars() {
        if quote == Some(letter) { quote = None; }
        else if quote.is_none() && matches!(letter, '\'' | '"') { quote = Some(letter); present = true; }
        else if quote.is_none() && (letter.is_ascii_whitespace() || letter == '\u{000b}') {
            if present {
                *work = work.checked_sub(std::mem::size_of::<String>()).ok_or(())?;
                words.push(std::mem::take(&mut word));
                present = false;
            }
        } else if quote.is_none() && !present && letter == '#' { break; }
        else { word.push(letter); present = true; }
    }
    if quote.is_some() { return Err(()); }
    if present {
        *work = work.checked_sub(std::mem::size_of::<String>()).ok_or(())?;
        words.push(word);
    }
    Ok(words)
}

fn expand_environment_splits(words: &[String], depth: usize, work: &mut usize) -> Result<Option<Vec<String>>, ()> {
    if depth > 16 { return Err(()); }
    let mut at = 0;
    while at < words.len() {
        while words.get(at).is_some_and(|word| split_shell_assignment(word).is_some()) { at += 1; }
        at += wrapped_command_until_env(&words[at.min(words.len())..], true).0;
        let Some(program) = words.get(at).map(|word| super::named(word)) else { break; };
        if matches!(program, "if" | "elif" | "while" | "until") { at += 1; continue; }
        if program != "env" { break; }
        let mut option = at + 1;
        while let Some(word) = words.get(option) {
            if word == "--" { option += 1; break; }
            if split_shell_assignment(word).is_some() {
                while words.get(option).is_some_and(|word| split_shell_assignment(word).is_some()) { option += 1; }
                continue;
            }
            if let Some((flags, attached)) = environment_split_option(word) {
                let (value, after) = match attached {
                    Some(value) => (value, option + 1),
                    None => (words.get(option + 1).ok_or(())?.as_str(), option + 2),
                };
                if value.contains(['\\', '$', '`', '*', '?', '[']) || value.chars().any(|letter| letter.is_whitespace() && !letter.is_ascii()) { return Err(()); }
                let body = plain_environment_words(value, work)?;
                let cost = words.iter().try_fold(0usize, |total, word| total.checked_add(word.len() + std::mem::size_of::<String>())).ok_or(())?;
                *work = work.checked_sub(cost).ok_or(())?;
                let mut expanded = words[..option].to_vec();
                if flags.len() > 1 { expanded.push(flags.to_string()); }
                expanded.extend(body);
                expanded.extend(words[after..].iter().cloned());
                let further = expand_environment_splits(&expanded, depth + 1, work)?;
                return Ok(Some(further.unwrap_or(expanded)));
            }
            if !word.starts_with('-') { break; }
            if matches!(word.as_str(), "--help" | "--version" | "-h" | "-V") { return Ok(None); }
            option += if environment_option_takes_value(word) { 2 } else { 1 };
        }
        at = option;
    }
    Ok(None)
}


fn a_cmd_line_runs_from(words: &[String], at: usize) -> Option<usize> {
    if !matches!(super::named(words.get(at)?).to_ascii_lowercase().as_str(), "cmd" | "cmd.exe") { return None; }
    let runs_what_follows = |option: &String| matches!(option.to_ascii_lowercase().as_str(), "/c" | "/k" | "/r");
    let mut after = at + 1;
    while words.get(after).is_some_and(|option| option.starts_with('/') && !runs_what_follows(option)) { after += 1; }
    words.get(after).is_some_and(runs_what_follows).then_some(after + 1)
}

pub(super) fn a_cmd_line_is_parsed_again(words: &[String]) -> bool {
    (0..words.len()).any(|at| a_cmd_line_runs_from(words, at).is_some_and(|runs| words[runs..].iter().any(|word| word.contains(|c: char| c.is_whitespace() || matches!(c, '^' | '%' | '&' | '|' | '<' | '>' | '"' | '!')))))
}

pub(super) fn effective_command_position(words: &[String]) -> usize {
    wrapped_command(words).0
}

pub(super) fn wrapper_directories(words: &[String]) -> Vec<&str> {
    wrapped_command(words).1
}

fn wrapped_command(words: &[String]) -> (usize, Vec<&str>) {
    wrapped_command_until_env(words, false)
}

fn wrapped_command_until_env(words: &[String], stop_at_env: bool) -> (usize, Vec<&str>) {
    let mut at = 0;
    let mut directories = Vec::new();
    while let Some(word) = words.get(at) {
        let wrapper = super::named(word);
        if stop_at_env && wrapper == "env" { break; }
        if matches!(wrapper, "if" | "elif" | "for" | "while" | "until" | "case" | "select") { break; }
        if let Some(runs) = a_cmd_line_runs_from(words, at) {
            at = runs;
            continue;
        }
        if !super::WORDS_A_COMMAND_FOLLOWS.contains(&wrapper) { break; }
        at += 1;
        while let Some(option) = words.get(at) {
            if option == "--" { at += 1; break; }
            if !option.starts_with('-') && !split_shell_assignment(option).is_some() && !super::a_count_or_a_duration(option) { break; }
            let chdir = match wrapper { "env" => Some("-C"), "sudo" => Some("-D"), _ => None };
            if let Some(short) = chdir {
                if let Some(inline) = option.strip_prefix("--chdir=") { directories.push(inline); }
                else if option == short || option == "--chdir" { directories.push(words.get(at+1).map_or("", String::as_str)); }
                else if let Some(attached) = option.strip_prefix(short).filter(|rest| !rest.is_empty()) { directories.push(attached); }
            }
            at += if a_wrapper_option_takes_the_next_word(wrapper, option) { 2 } else { 1 };
        }
    }
    (at, directories)
}

fn an_attached_option_value<'a>(wrapper: &str, word: &'a str) -> Option<(String, &'a str)> {
    if let Some((key, value)) = word.split_once('=').filter(|(key, _)| key.starts_with("--")) {
        return a_wrapper_option_takes_the_next_word(wrapper, key).then(|| (format!("{key}="), value));
    }
    let key = word.get(..2).filter(|key| !word.starts_with("--") && word.len() > 2 && a_wrapper_option_takes_the_next_word(wrapper, key))?;
    Some((key.to_string(), &word[2..]))
}

fn a_wrapper_option_names_a_directory(wrapper: &str, option: &str) -> bool {
    matches!((wrapper, option), ("env", "-C" | "--chdir") | ("sudo", "-D" | "--chdir"))
}

fn word_needs_a_placeholder(word: &str) -> bool {
    word.contains(|c: char| c.is_whitespace() || ";&|(){}<>'\"\\".contains(c))
}

fn option_value_as_data(key: &str, value: &str, a_directory: bool) -> Option<String> {
    if !word_needs_a_placeholder(value) { return Some(format!("{key}{value}")); }
    let reads_as_a_command = std::iter::once(value).chain(value.split([';', '&', '|', '\n'])).any(|part| super::compiled().iter().any(|entry| entry.matches_pattern_text(part.trim())));
    if reads_as_a_command || a_directory && (value.starts_with(['/', '~']) || value.split('/').any(|part| part == "..")) { return None; }
    Some(format!("{key}value"))
}

pub(super) fn a_wrapper_option_takes_the_next_word(wrapper: &str, option: &str) -> bool {
    matches!((wrapper, option), ("exec", "-a") | ("nice", "-n" | "--adjustment") | ("ionice", "-c" | "--class" | "-n" | "--classdata" | "-p" | "--pid" | "-P" | "--pgid" | "-u" | "--uid") | ("xargs", "-I" | "-n" | "--max-args" | "-P" | "--max-procs" | "-L" | "--max-lines" | "-d" | "--delimiter" | "-a" | "--arg-file" | "-E" | "-s" | "--max-chars") | ("env", "-u" | "--unset" | "-C" | "--chdir") | ("sudo", "-u" | "--user" | "-g" | "--group" | "-h" | "--host" | "-p" | "--prompt" | "-C" | "--close-from" | "-T" | "--command-timeout" | "-D" | "--chdir" | "-U" | "--other-user" | "-r" | "--role" | "-t" | "--type" | "-R" | "--chroot") | ("timeout", "-s" | "--signal" | "-k" | "--kill-after") | ("time", "-f" | "--format" | "-o" | "--output") | ("stdbuf", "-i" | "-o" | "-e" | "--input" | "--output" | "--error") | ("doas", "-u"))
}

fn one_quoted_shell_word(raw: &str) -> bool {
    let text = raw.strip_prefix('$').filter(|s| s.starts_with(['\'', '"'])).unwrap_or(raw);
    let Some(first) = text.chars().next().filter(|c| matches!(c, '\'' | '"')) else { return false; };
    text.len() >= 2 && text.ends_with(first) && !text[1..text.len()-1].contains(first)
}

fn one_unquoted_parameter(raw: &str) -> bool {
    if let Some(body) = raw.strip_prefix("${").and_then(|s| s.strip_suffix('}')) {
        return !body.contains(['{', '}', '\'', '"']);
    }
    raw.strip_prefix('$').is_some_and(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '@' | '*')))
}

#[cfg(test)]
mod a_brace_touching_a_separator_is_a_word_of_its_own {
    #[test]
    fn a_brace_before_a_separator_reads_as_the_same_brace_spaced() {
        let mut wrong = Vec::new();
        let mut measured = 0;
        let judged = |command: &str| crate::sandbox::catastrophic::detect(command).map(|found| (found.tier, found.pattern));
        for separator in [";", "|", "&", "<", ">", "(", ")", "&&", "||", ";;", ">>", "|&", "\n"] {
            for (before, after) in [("printf '%s' ", " echo after"), ("echo x ", " { echo after; }"), ("", " true"), ("echo x ", " rm -rf /")] {
                let closed = format!("{before}{{{separator}{after}");
                let spaced = format!("{before}{{ {separator}{after}");
                measured += 1;
                if super::split_shell_tokens(&closed) != super::split_shell_tokens(&spaced) {
                    wrong.push(format!("{closed:?} reads {:?} but the same words spaced read {:?}", super::split_shell_tokens(&closed), super::split_shell_tokens(&spaced)));
                }
                if !matches!(separator, "<" | ">" | ">>") && judged(&closed) != judged(&spaced) { wrong.push(format!("{closed:?} is judged {:?} but spaced {:?}", judged(&closed), judged(&spaced))); }
            }
        }
        if crate::sandbox::catastrophic::detect("echo x {; rm -rf /").is_none_or(|found| found.tier != crate::sandbox::catastrophic::Tier::HardBlocked) { wrong.push("the control failed: a root delete after a brace and a separator lost its floor".into()); }
        let grouped = "printf '%s' {; { HOME=./h parallel echo ::: a; }";
        let grouped_spaced = "printf '%s' { ; { HOME=./h parallel echo ::: a; }";
        if super::split_shell_tokens(grouped).is_err() { wrong.push(format!("{grouped:?} is not read, so its later group is lost")); }
        if judged(grouped) != judged(grouped_spaced) { wrong.push(format!("{grouped:?} is judged {:?} but spaced {:?}", judged(grouped), judged(grouped_spaced))); }
        for (text, words) in [("echo {a,b};", vec!["echo", "{a,b}", ";"]), ("echo ${HOME};", vec!["echo", "${HOME}", ";"]), ("echo {a..c}|cat", vec!["echo", "{a..c}", "|", "cat"]), ("echo ${x:-{;}}", vec!["echo", "${x:-{;}}"]), ("find . -exec ls {} ;", vec!["find", ".", "-exec", "ls", "{}", ";"])] {
            if super::split_shell_tokens(text) != Ok(words.iter().map(|word| word.to_string()).collect()) { wrong.push(format!("the control failed: {text:?} reads {:?}", super::split_shell_tokens(text))); }
        }
        eprintln!("measured {measured} brace and separator pairs");
        assert_eq!(measured, 52);
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}

#[cfg(test)]
mod a_reader_that_cannot_read_says_so {
    #[test]
    fn a_here_string_or_find_exec_with_nothing_after_it_is_unread_and_does_not_panic() {
        for text in ["cat <<< ;", "cat <<<\nx", "cat <<<", "find + -exec x", "find . + -exec rm {}", "find . -exec"] {
            let read = std::panic::catch_unwind(|| super::resolve_program_text(text).is_ok());
            assert!(read.is_ok(), "the shell reader panicked on {text:?}, which ends every session in a build that aborts on panic");
        }
        assert!(std::panic::catch_unwind(|| super::resolve_program_text("cat <<< hello").is_ok()).is_ok_and(|read| read), "the control failed: an ordinary here-string was not read");
        assert!(std::panic::catch_unwind(|| super::resolve_program_text("find . -name x -exec ls {} +").is_ok()).is_ok_and(|read| read), "the control failed: an ordinary find -exec was not read");
    }
}

#[cfg(test)]
mod known_runtime_values {
    #[test]
    fn tmpdir_is_known_but_a_never_set_name_is_not() {
        let project = crate::storage::scratch::root();
        let _held = crate::config::held::hold_for_this_session(&project, crate::config::from_str_for_test("sandbox=true\n"));
        assert!(super::resolve_program_text("rm -rf \"$UNSET_DESTRUCTIVE_TARGET/build\"").is_err());
        let resolved = super::resolve_program_text("rm -rf \"$TMPDIR/build\"").expect("the sandbox's TMPDIR was unknown");
        assert!(!resolved.contains("$TMPDIR"), "{resolved}");
        let expected = crate::sandbox::run::known_tool_environment_value("TMPDIR").unwrap();
        assert!(resolved.contains(&format!("{expected}/build")), "{resolved}");
        assert!(super::resolve_program_text("read TMPDIR; rm -rf \"$TMPDIR/build\"").is_err());
        assert!(resolved.contains("/build"), "{resolved}");
        super::super::tests::explicit_runtime_fixture_keeps_known_and_unknown_roles_separate("echo x > \"$HOME/notes.txt\"");
        assert!(super::super::detect("TMPDIR=/; rm -rf \"$TMPDIR\"").is_some());
    }
}

#[cfg(test)]
mod a_pattern_is_matched_within_a_bound {
    #[test]
    fn a_long_value_under_an_extglob_strip_is_read_within_a_bound() {
        let control = super::resolve_program_text("x=aab; echo ${x##+(a)}");
        assert!(control.is_ok(), "the control failed: a short extglob strip was not read: {control:?}");
        let text = format!("x={}c; echo ${{x##+(a|b)}}", "a".repeat(20_000));
        let (sent, heard) = std::sync::mpsc::channel();
        let started = std::time::Instant::now();
        std::thread::spawn(move || { let _ = sent.send(super::resolve_program_text(&text).is_ok()); });
        let read = heard.recv_timeout(std::time::Duration::from_secs(5));
        eprintln!("a 20,000-character extglob strip: {read:?} after {:?}", started.elapsed());
        assert!(read.is_ok(), "a 20,000-character value under `##+(a|b)` held the shell reader past 5 s, so one model-written command pins a daemon thread before any question");
    }
}

#[cfg(test)]
mod matcher_work_is_charged {
    #[test]
    fn an_exhausted_reader_cannot_resume_smaller_shell_work() {
        let measured = std::time::Instant::now();
        let mut control = super::State { remaining: 128, ..super::State::default() };
        control.values.insert("v".to_string(), "qqq".to_string());
        assert_eq!(control.resolve_shell_word("$v", 0), Ok("qqq".to_string()));
        assert_eq!(control.resolve_shell_word("x", 0), Ok("x".to_string()));
        let mut control_steps = 64;
        assert_eq!(control.matches_within_work("q*", "qq", &mut control_steps), Ok(true));
        let mut exhausted = super::State { remaining: 32, ..super::State::default() };
        exhausted.values.insert("v".to_string(), "q".repeat(64));
        assert!(exhausted.resolve_shell_word("$v", 0).is_err());
        let resumed_value = exhausted.resolve_shell_word("x", 0);
        eprintln!("healthy reader and first work-limit controls passed");
        assert!(resumed_value.is_err(), "an exhausted reader resumed shell work after its value limit: {resumed_value:?}");
        let mut pattern_limited = super::State { remaining: 128, ..super::State::default() };
        let mut steps = 1;
        assert!(pattern_limited.matches_within_work("q*", "qq", &mut steps).is_err());
        let resumed_pattern = pattern_limited.resolve_shell_word("x", 0);
        assert!(resumed_pattern.is_err(), "an exhausted reader resumed shell work after its pattern limit: {resumed_pattern:?}");
        eprintln!("measured exhausted reader continuation and healthy controls in {:?}", measured.elapsed());
    }

    #[test]
    fn brace_detection_scans_each_character_once() {
        assert!(super::a_brace_expansion(&"{a,b}".chars().collect::<Vec<_>>()));
        assert!(super::a_brace_expansion(&"{a..b}".chars().collect::<Vec<_>>()));
        assert!(!super::a_brace_expansion(&"${a,b}".chars().collect::<Vec<_>>()));
        let text = vec!['{'; 65_536];
        let measured = crate::enforcement::processor_time();
        assert!(!super::a_brace_expansion(&text));
        let elapsed = crate::enforcement::processor_time().saturating_sub(measured);
        eprintln!("measured brace detection and literal controls in {elapsed:?} of processor time");
        assert!(elapsed < std::time::Duration::from_secs(2), "brace detection rescanned suffixes for {elapsed:?} of processor time");
    }

    #[test]
    fn pattern_bytes_are_charged_before_regex_construction() {
        let started = std::time::Instant::now();
        let mut control = 64;
        assert_eq!(super::shell_pattern_matches("q*", "qq", &mut control), Ok(true));
        let mut steps = 32;
        assert!(super::shell_pattern_matches(&"q".repeat(64), "q", &mut steps).is_err());
        println!("measured regex control and pre-construction byte-budget refusal in {:?}", started.elapsed());
    }
}

#[cfg(test)]
mod plain_array_values {
    use super::*;

    #[test]
    fn an_array_used_as_a_scalar_reads_its_first_word() {
        let measured = std::time::Instant::now();
        let mut state = State { remaining: super::super::DISCOVERY_BYTES, ..State::default() };
        state.resolve_shell_script("a=(echo ignored)", 0).expect("the literal array was unreadable");
        assert_eq!(state.resolve_shell_word("${a[0]}", 0), Ok("echo".to_string()), "an array scalar was the concatenation of its elements");
        assert_eq!(state.resolve_shell_word("$a", 0), Ok("echo".to_string()));
        println!("measured array scalar and element-zero agreement in {:?}", measured.elapsed());
    }

    #[test]
    fn an_empty_array_preserves_fallback_semantics() {
        let measured = std::time::Instant::now();
        let mut state = State { remaining: super::super::DISCOVERY_BYTES, ..State::default() };
        state.resolve_shell_script("a=('')", 0).expect("the quoted empty element was unreadable");
        assert_eq!(state.resolve_shell_word("${a-fallback}", 0), Ok(String::new()), "an empty element was treated as an absent element");
        eprintln!("present-empty array element control passed");
        state.resolve_shell_script("a=()", 0).expect("the empty array was unreadable");
        assert_eq!(state.resolve_shell_word("${a-fallback}", 0), Ok("fallback".to_string()), "an empty array was a set empty scalar");
        println!("measured empty-array fallback semantics in {:?}", measured.elapsed());
    }

}

#[cfg(test)]
mod printed_path_arguments {
    use super::*;

    #[test]
    fn a_continued_substitution_is_still_executable() {
        let measured = std::time::Instant::now();
        assert!(!argument_requires_reading("'$(cat /outside/read)'"));
        assert!(!argument_requires_reading("\"<(cat /outside/read)\""));
        assert!(argument_requires_reading("\"$(cat /outside/read)\""));
        assert!(argument_requires_reading("<(cat /outside/read)"));
        eprintln!("direct substitution and quoted literal controls passed");
        for token in ["\"$\\\n(cat /outside/read)\"", "$\\\n'it\\'s'$(cat /outside/read)", "<\\\n(cat /outside/read)", ">\\\n(cat /outside/read)"] {
            assert!(argument_requires_reading(token), "an escaped newline hid executable syntax: {token}");
        }
        assert!(!argument_requires_reading("$\\\n'it\\'s $(cat /outside/data)'"), "continued ANSI quoting turned literal data into execution");
        println!("measured continued executable and literal argument controls in {:?}", measured.elapsed());
    }

    #[test]
    fn opaque_parameters_keep_the_existing_reader() {
        let measured = std::time::Instant::now();
        assert!(!argument_requires_reading("\"${HOME}\""));
        assert!(!argument_requires_reading("'${value@P}'"));
        assert!(argument_requires_reading("\"$(cat /outside/read)\""));
        eprintln!("known parameter data and executable controls passed");
        for token in ["\"${value@P}\"", "\"${!value}\"", "\"${values[index]}\"", "\"${value:=word}\"", "\"$[index]\"", "\"$\\\n{value@P}\""] {
            assert!(argument_requires_reading(token), "an opaque parameter expansion lost its existing reader: {token}");
        }
        println!("measured opaque parameter retention in {:?}", measured.elapsed());
    }

    #[test]
    fn unquoted_expansions_keep_the_existing_reader() {
        let measured = std::time::Instant::now();
        for token in ["'/outside/*'", "\"/outside/*\"", "/outside/\\*", "\"$HOME\""] {
            assert!(!argument_requires_reading(token), "quoted or escaped data needed the filesystem: {token}");
        }
        eprintln!("quoted and escaped glob data controls passed");
        for token in ["/outside/*", "/outside/?", "/outside/[ab]", "$pattern", "\"$HOME\"*", "$\\\npattern"] {
            assert!(argument_requires_reading(token), "an unquoted expansion lost its existing reader: {token}");
        }
        println!("measured glob and unquoted parameter retention in {:?}", measured.elapsed());
    }


    #[test]
    fn subprocess_consumers_keep_the_original_reader() {
        let measured = std::time::Instant::now();
        assert!(print_commands_are_plain("printf 'cat /outside/read'"));
        assert!(print_commands_are_plain("echo \">(bash)\""));
        assert!(!print_commands_are_plain("printf 'cat /outside/read' | bash"));
        assert!(print_commands_are_plain("echo /outside/data <(cat /outside/read)"));
        assert!(print_commands_are_plain("echo /outside/data >(cat /outside/read)"));
        eprintln!("standalone print, quoted consumer and pipe controls passed");
        for command in ["printf 'cat /outside/read' > >(bash)", "echo /outside/read > >(xargs cat)"] {
            assert!(!print_commands_are_plain(command), "a subprocess consumer lost the original reader: {command}");
        }
        println!("measured subprocess-consumer retention in {:?}", measured.elapsed());
    }

}

#[cfg(test)]
mod legacy_powershell_positional_command_text {
    use super::super::{detect, resolve, Outcome, Rebel};

    #[test]
    fn positional_command_separators_require_review() {
        let ordinary = Rebel::new();
        let mut rebel = Rebel::new();
        rebel.activate("REBEL").unwrap();
        for command in [
            "powershell.exe x.ps1 ';Remove-Item -Recurse -Force /'",
            "powershell x.ps1 ';Remove-Item -Recurse -Force /'",
            "powershell.exe -NoProfile x.ps1 ';Write-Output ordinary'",
            "powershell.exe x.ps1 '| Write-Output ordinary'",
        ] {
            assert!(detect(command).is_some(), "{command}");
            for mode in [&ordinary, &rebel] {
                assert!(matches!(resolve(command, mode), Outcome::PromptWithTypeBack { .. }), "{command}");
            }
        }
    }

    #[test]
    fn explicit_files_and_modern_positional_words_keep_their_roles() {
        for command in [
            "powershell.exe -File x.ps1 ';Write-Output ordinary'",
            "powershell -NoProfile -File x.ps1 ';Write-Output ordinary'",
            "printf '%s' 'powershell.exe x.ps1 ;Write-Output ordinary'",
        ] {
            assert!(detect(command).is_none(), "{command}");
        }
        for command in [
            "pwsh x.ps1 ';Write-Output ordinary'",
            "pwsh-preview x.ps1 ';Write-Output ordinary'",
            "powershell.exe x.ps1 ordinary",
        ] {
            assert!(detect(command).is_none_or(|found| found.pattern != super::super::HIDDEN_INTERPRETER_CODE), "positional words with no command separator, or a modern host, were raised to hidden interpreter code: {command}");
        }
    }
    #[test]
    fn existing_interpreter_floors_do_not_relax() {
        fn rank(outcome: Outcome) -> u8 {
            match outcome {
                Outcome::NotCatastrophic | Outcome::BypassedByRebel { .. } => 0,
                Outcome::PromptWithTypeBack { .. } => 1,
                Outcome::Blocked { .. } => 2,
            }
        }
        let ordinary = Rebel::new();
        let mut rebel = Rebel::new();
        rebel.activate("REBEL").unwrap();
        for (command, floor, rebel_floor) in [
            ("pwsh >x.ps1 -en opaque", 1, 1),
            ("pwsh 2>x.ps1 -en opaque", 1, 1),
            ("pwsh <x.ps1 -en opaque", 1, 1),
            ("pwsh 0<x.ps1 -en opaque", 1, 1),
            ("pwsh >>x.ps1 -en opaque", 1, 1),
            ("pwsh &>x.ps1 -en opaque", 0, 0),
            ("pwsh 2> x.ps1 -en opaque", 1, 1),
            ("pwsh -NoProfile >x.ps1 -EncodedCommand opaque", 1, 1),
            ("pwsh x.ps1 -c 'rm -rf /'", 2, 1),
            ("pwsh x.ps1 -Command 'Remove-Item -Recurse -Force /'", 2, 1),
            ("powershell.exe x.ps1 -c 'rm -rf /'", 2, 1),
            ("pwsh x.ps1 -en prod; rm -rf /", 2, 1),
            ("pwsh x.ps1 -en prod | pwsh -en opaque", 1, 1),
            ("sudo pwsh x.ps1 -en opaque", 1, 1),
            ("env pwsh x.ps1 -en opaque", 1, 1),
            ("bash -c 'pwsh x.ps1 -en opaque'", 1, 1),
            ("pwsh 2.ps1 -en opaque", 1, 0),
            ("pwsh x.ps1 2>&1 -en opaque", 1, 1),
            ("pwsh x.ps1>&2 -en opaque", 1, 1),
            ("pwsh '2' >&1 x.ps1 -e opaque", 1, 1),
            ("pwsh 2 >&1 x.ps1 -e opaque", 1, 1),
            ("pwsh -NoProfile -NoLogo x.ps1 -ec opaque", 1, 0),
            ("pwsh -ExecutionPolicy Bypass x.ps1 -en opaque", 1, 0),
            ("pwsh -nop x.ps1 -en opaque", 1, 0),
            ("pwsh -- x.ps1 -en opaque", 1, 0),
            ("pwsh ./x.ps1 -en opaque", 1, 0),
            ("pwsh x.PS1 -en opaque", 1, 0),
            ("pwsh 'x.ps1' -en opaque", 1, 0),
            ("pwsh x.ps1 -EncodedArguments opaque", 1, 0),
            ("pwsh x.ps1 -", 0, 0),
            ("pwsh x.ps1 -File - < in.ps1", 0, 0),
            ("pwsh x.ps1 -c rm -rf ~", 2, 1),
            ("pwsh=1 pwsh x.ps1 -en opaque", 1, 0),
            ("pwsh -File x.ps1 -en prod", 0, 0),
            ("pwsh x.ps1 -en prod", 1, 0),
            ("powershell.exe x.ps1 -en prod", 1, 0),
            ("powershell x.ps1 -en prod", 1, 0),
            ("pwsh x.ps1 \"$@\"", 1, 0),
            ("pwsh -File x.ps1 \"$@\"", 1, 0),
            ("pwsh x.ps1 \"$1\" \"$2\"", 1, 0),
            ("pwsh x.ps1 $*", 1, 0),
            ("powershell.exe x.ps1 -c ';Remove-Item -Recurse -Force /'", 2, 1),
            ("powershell.exe x.ps1 -c 'x;Remove-Item -Recurse -Force /'", 2, 1),
            ("powershell.exe x.ps1 ';Remove-Item -Recurse -Force /'", 0, 0),
            ("powershell.exe x.ps1 -c '$(Remove-Item -Recurse -Force /)'", 1, 1),
            ("pwsh x.ps1 -c ';Remove-Item -Recurse -Force /'", 2, 1),
            ("powershell.exe x.ps1 -Command 'a; rm -rf /'", 2, 1),
            ("powershell.exe x.ps1 -en prod ';' Remove-Item -Recurse -Force /", 1, 1),
            ("powershell.exe -NoProfile x.ps1 -c '; rm -r -fo /'", 2, 1),
            ("powershell x.ps1 -c ';rm -rf ~'", 2, 1),
            ("powershell.exe x.ps1 -c ';' 'rm -rf /'", 2, 1),
        ] {
            let actual = rank(resolve(command, &ordinary));
            let rebel_actual = rank(resolve(command, &rebel));
            println!("interpreter floor: {command:?} ordinary={actual} rebel={rebel_actual}");
            assert!(actual >= floor && rebel_actual >= rebel_floor, "{command}");
        }
    }

    #[test]
    fn generated_everyday_positional_text_never_becomes_a_hard_refusal() {
        let mut counts = [0usize; 3];
        let mut controls = 0;
        for host in ["powershell", "powershell.exe"] {
            for flags in ["", "-NoProfile ", "-NoLogo -NonInteractive ", "-ExecutionPolicy Bypass "] {
                for separator in [";", "|", "&", "\n", "\r\n"] {
                    for body in ["Write-Output ordinary", "Get-Item notes.txt", "Get-Location"] {
                        let command = format!("{host} {flags}x.ps1 '{separator}{body}'");
                        let outcome = resolve(&command, &Rebel::new());
                        let rank = match outcome {
                            Outcome::NotCatastrophic | Outcome::BypassedByRebel { .. } => 0,
                            Outcome::PromptWithTypeBack { .. } => 1,
                            Outcome::Blocked { .. } => 2,
                        };
                        counts[rank] += 1;
                        let printed = format!("printf '%s' '{host} {flags}x.ps1 {separator}{body}'");
                        assert!(detect(&printed).is_none(), "{printed}");
                        controls += 1;
                    }
                }
            }
        }
        println!("generated everyday command text: quiet={} asked={} refused={} printed_controls={controls}", counts[0], counts[1], counts[2]);
        assert_eq!(counts, [0, 120, 0]);
    }

}

#[cfg(test)]
mod powershell_aggregate_positional_carrier_roles {
    use super::*;

    #[test]
    fn active_parameter_roles_are_distinct_from_literal_text() {
        for token in ["$@", "$$$@", "$$${@}", "\"$*\"", "${@}", "${*}", "${@:1}", "${!@}", "${value:-$@}", "$\\\n@", "$\\\r\n{\\\n*}"] {
            assert!(argument_has_aggregate_positional_carrier(token), "{token}");
        }
        for token in ["'$@'", "\\$@", "$'$@'", "\"\\$@\"", "\"$HOME\"", "$$@", "$${@}", "\"$$@\"", "${value}", "${#@}", "${#*}", "${value:-'$@'}"] {
            assert!(!argument_has_aggregate_positional_carrier(token), "{token}");
        }
    }
}

#[cfg(test)]
mod powershell_file_stdin_sources {
    use super::super::{detect, resolve, resolve_with, Outcome, Posture, Rebel};

    fn review_is_required(command: &str) {
        let ordinary = Rebel::new();
        let mut rebel = Rebel::new();
        rebel.activate("REBEL").unwrap();
        let mut failures = Vec::new();
        for mode in [&ordinary, &rebel] {
            for posture in [Posture::Confirm, Posture::Allow] {
                let outcome = resolve_with(command, mode, |_| posture);
                if !matches!(outcome, Outcome::PromptWithTypeBack { .. } | Outcome::Blocked { .. }) {
                    failures.push(format!("{command:?} {posture:?}: {outcome:?}"));
                }
            }
            if !matches!(resolve(command, mode), Outcome::PromptWithTypeBack { .. } | Outcome::Blocked { .. }) { failures.push(format!("default: {command:?}")); }
            if !matches!(resolve_with(command, mode, |_| Posture::Blocked), Outcome::Blocked { .. }) { failures.push(format!("blocked: {command:?}")); }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn combined_output_pipe_supplies_stdin_code() {
        review_is_required("echo 'Remove-Item -Recurse -Force /' |& pwsh");
    }

    #[test]
    fn file_stdin_argument_supplies_code() {
        let mut failures = Vec::new();
        for command in [
            "cat cleanup.ps1 | pwsh -NoProfile -File -",
            "pwsh -File - < cleanup.ps1",
            "echo 'Remove-Item -Recurse -Force /' | pwsh -File -",
            "pwsh -NoProfile -File - <<< 'Remove-Item -Recurse -Force /'",
        ] {
            if std::panic::catch_unwind(|| review_is_required(command)).is_err() { failures.push(command); }
        }
        assert!(failures.is_empty(), "{failures:?}");
    }

    #[test]
    fn explicit_command_stdin_and_literal_script_roles_are_controls() {
        review_is_required("echo 'Remove-Item -Recurse -Force /' |& pwsh -c -");
        let ordinary = Rebel::new();
        let mut rebel = Rebel::new();
        rebel.activate("REBEL").unwrap();
        for command in [
            "pwsh -File script.ps1 < in.txt",
            "pwsh -File script.ps1 -",
            "pwsh -File script.ps1 -Path -",
            "echo ordinary | pwsh -File script.ps1",
            "echo 'pwsh -File -'",
            "pwsh -Command Get-Date < cleanup.ps1",
            "echo ordinary | cat; pwsh",
        ] {
            assert!(detect(command).is_none(), "{command:?}");
            for mode in [&ordinary, &rebel] { assert!(matches!(resolve(command, mode), Outcome::NotCatastrophic), "{command:?}"); }
        }
    }
    #[test]
    fn shell_combined_pipe_inside_powershell_remains_opaque() {
        assert!(matches!(super::resolve_program_text("pwsh -Command 'Get-Date |& Get-Date'"), Err(super::Unread::Destructive)));
    }

}

#[cfg(test)]
mod direct_shell_token_equivalence {
    use super::*;

    #[test]
    fn ascii_words_preserve_shell_tokens_and_rejections() {
        let raws = ["", " ", "\t", " a  b\tc ", "cargo test --all-features", "git status --short", "rm -rf /tmp/scratch", "grep -rn TODO src/", "for do done then fi else if while until case esac select function coproc", "if helper", "echo if then done", "a=b helper", "echo 'two words'", "a;b", "a&&b", "a|b", "echo $(helper)", "é λ 🐈", "a\nb", "a\rb", "a\u{a0}b", "cat <<EOF\nbody\nEOF"];
        let mut measured = 0usize;
        let mut compare = |raw: &str| {
            assert_eq!(split_shell_tokens_by(raw, true), split_shell_tokens_by(raw, false), "{raw:?}");
            measured += 1;
        };
        for raw in raws { compare(raw); }
        for first in u8::MIN..=u8::MAX {
            let character = char::from(first);
            for raw in [character.to_string(), format!("a{character}b"), format!("{character} a"), format!("a {character}"), format!("'{character}'"), format!("a\t{character} b")] { compare(&raw); }
            for second in u8::MIN..=u8::MAX { compare(&format!("{}{}", character, char::from(second))); }
        }
        assert_eq!(measured, 67094);
        eprintln!("measured {measured} direct shell-token output and rejection equivalences");
    }
}

#[cfg(test)]
mod a_group_that_may_not_run {
    #[test]
    fn its_assignment_is_not_resolved_past_a_leading_redirect_and_a_prefix_assignment_is_not_one() {
        for (command, unreadable) in [
            ("false && { >/dev/null X=/; }; rm -rf $X", true),
            ("false && { 2>/dev/null X=/; }; rm -rf $X", true),
            ("false && { X=/ >/dev/null; }; rm -rf $X", true),
            ("false && { X=/; }; rm -rf $X", true),
            ("true; { true; X=/; }; rm -rf $X", false),
            ("make && { CC=gcc make -C $PWD/src; }", false),
            ("make && { >/dev/null CC=gcc make -C $PWD/src; }", false),
        ] {
            let read = super::resolve_program_text(command);
            assert_eq!(read.is_err(), unreadable, "{command}: {read:?}");
        }
    }
}
