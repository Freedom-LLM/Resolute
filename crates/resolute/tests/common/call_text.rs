#![allow(dead_code)]

pub fn as_live_tokens(shipping: &str) -> String {
    let text: Vec<char> = shipping.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(text.len());
    let mut pending_space = false;
    let mut i = 0usize;
    while i < text.len() {
        let c = text[i];
        if c == '/' && text.get(i + 1) == Some(&'/') {
            while i < text.len() && text[i] != '\n' {
                i += 1;
            }
            pending_space = true;
            continue;
        }
        if c == '/' && text.get(i + 1) == Some(&'*') {
            let mut depth = 0usize;
            while i < text.len() {
                if text[i] == '/' && text.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if text[i] == '*' && text.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            pending_space = true;
            continue;
        }
        if c.is_whitespace() {
            pending_space = true;
            i += 1;
            continue;
        }
        if pending_space {
            if out.last().is_some_and(|last| word_char(*last)) && word_char(c) {
                out.push(' ');
            }
            pending_space = false;
        }
        let literal_ends = literal_ends(&text, i);
        match literal_ends {
            Some(end) => {
                out.extend(&text[i..end]);
                i = end;
            }
            None => {
                out.push(c);
                i += 1;
            }
        }
    }
    out.into_iter().collect()
}

pub fn live_code_says(shipping: &str, needle: &str) -> bool {
    let code: Vec<char> = as_live_tokens(shipping).chars().collect();
    let wanted: Vec<char> = as_live_tokens(needle).chars().collect();
    let mut i = 0usize;
    while i + wanted.len() <= code.len() {
        let bounded_before = !(i > 0
            && wanted.first().is_some_and(|c| word_char(*c))
            && word_char(code[i - 1]));
        let bounded_after = !(wanted.last().is_some_and(|c| word_char(*c))
            && code.get(i + wanted.len()).is_some_and(|c| word_char(*c)));
        if code[i..i + wanted.len()] == *wanted && bounded_before && bounded_after {
            return true;
        }
        i += 1;
    }
    false
}

pub fn live_string_literals(shipping: &str) -> Vec<String> {
    let code: Vec<char> = as_live_tokens(shipping).chars().collect();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < code.len() {
        let opens_a_word = i > 0 && word_char(code[i - 1]);
        let (open, end) = match code[i] {
            '"' => (i, quoted_ends(&code, i)),
            'r' if !opens_a_word => match raw_ends(&code, i) {
                Some(end) => (i, end),
                None => {
                    i += 1;
                    continue;
                }
            },
            '\'' => {
                i = char_ends(&code, i).unwrap_or(i + 1);
                continue;
            }
            _ => {
                i += 1;
                continue;
            }
        };
        let raw: String = code[open..end].iter().collect();
        let body = raw
            .trim_start_matches('r')
            .trim_matches('#')
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
            .unwrap_or_default()
            .to_string();
        out.push(joined_across_lines(&body));
        i = end;
    }
    out
}

fn joined_across_lines(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&'\n') {
            while chars.peek().is_some_and(|next| next.is_whitespace()) {
                chars.next();
            }
            continue;
        }
        out.push(c);
    }
    out
}

pub fn calls_to(shipping: &str, path: &str) -> Vec<Vec<String>> {
    let code = as_live_tokens(shipping);
    let names = names_for(&code, path);
    calls_named(&code, &names)
}

fn path_matches(candidate: &str, wanted: &str) -> bool {
    candidate == wanted || candidate.strip_suffix(wanted).is_some_and(|head| head.ends_with("::"))
}

fn imports(tree: &str, prefix: &str, out: &mut Vec<(String, String)>) {
    let tree = tree.trim();
    if let Some(open) = tree.find('{') {
        let close = tree.rfind('}').expect("an import group is closed");
        let head = tree[..open].trim_end_matches("::");
        let prefix = format!("{prefix}{head}");
        let mut depth = 0;
        let mut start = open + 1;
        for (at, c) in tree.char_indices().take_while(|(at, _)| *at < close).skip_while(|(at, _)| *at <= open) {
            match c {
                '{' => depth += 1,
                '}' => depth -= 1,
                ',' if depth == 0 => {
                    imports(&tree[start..at], &format!("{prefix}::"), out);
                    start = at + 1;
                }
                _ => {}
            }
        }
        imports(&tree[start..close], &format!("{prefix}::"), out);
    } else {
        let (path, alias) = tree.split_once(" as ").map_or((tree, None), |(path, alias)| (path, Some(alias.trim())));
        if path.is_empty() || path == "*" { return; }
        let path = if path == "self" { prefix.trim_end_matches("::").to_string() } else { format!("{prefix}{path}") };
        let alias = alias.map(str::to_string).unwrap_or_else(|| path.rsplit("::").next().unwrap().to_string());
        out.push((path, alias));
    }
}

pub fn names_for(code: &str, path: &str) -> Vec<String> {
    let path = as_live_tokens(path);
    let code = as_live_tokens(&code_mask(code));
    let mut names = vec![path.clone()];
    let mut imported = Vec::new();
    let uses = regex::Regex::new(r"\buse\s+([^;]+);").unwrap();
    for capture in uses.captures_iter(&code) {
        imports(&capture[1], "", &mut imported);
    }
    for (candidate, alias) in imported {
        let mut boundary = path.len();
        loop {
            if (path.contains("::") || candidate == path) && path_matches(&candidate, &path[..boundary]) {
                let name = format!("{alias}{}", &path[boundary..]);
                if !names.contains(&name) { names.push(name); }
            }
            let Some(at) = path[..boundary].rfind("::") else { break };
            boundary = at;
        }
    }
    let bindings = regex::Regex::new(r"\blet\s+(?:mut\s+)?(\w+)(?:\s*:[^=;]+)?\s*=\s*([\w:]+);").unwrap();
    for capture in bindings.captures_iter(&code) {
        if (path.contains("::") || capture[2] == path) && path_matches(&capture[2], &path) && !names.iter().any(|name| name == &capture[1]) {
            names.push(capture[1].to_string());
        }
    }
    names
}

pub fn calls_named(code: &str, names: &[String]) -> Vec<Vec<String>> {
    let chars: Vec<char> = code.chars().collect();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        if let Some(end) = literal_ends(&chars, i) { i = end; continue; }
        if chars[i] != '(' { i += 1; continue; }
        let callee_began = chars[..i]
            .iter()
            .rposition(|c| !(word_char(*c) || matches!(c, ':' | '.')))
            .map(|end| end + 1)
            .unwrap_or(0);
        let callee: String = chars[callee_began..i].iter().collect();
        let defined: String = chars[callee_began.saturating_sub(3)..callee_began].iter().collect();
        let named = names.iter().any(|name| {
            callee == *name
                || callee
                    .strip_suffix(name.as_str())
                    .is_some_and(|head| head.ends_with("::") || head.ends_with('.'))
        });
        let close = matching_paren(&chars, i);
        if named && defined != "fn " {
            out.push(top_level_arguments(&chars[i + 1..close]));
        }
        i += 1;
    }
    out
}

fn top_level_arguments(inside: &[char]) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i64;
    let mut current = String::new();
    let mut i = 0usize;
    while i < inside.len() {
        let c = inside[i];
        let literal_ends = literal_ends(inside, i);
        if let Some(end) = literal_ends {
            current.extend(&inside[i..end]);
            i = end;
            continue;
        }
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                out.push(std::mem::take(&mut current));
                i += 1;
                continue;
            }
            _ => {}
        }
        current.push(c);
        i += 1;
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn matching_paren(chars: &[char], open: usize) -> usize {
    let mut depth = 0i64;
    let mut i = open;
    while i < chars.len() {
        if let Some(end) = literal_ends(chars, i) { i = end; continue; }
        match chars[i] {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth == 0 { return i; }
            }
            _ => {}
        }
        i += 1;
    }
    chars.len()
}

fn find_word(chars: &[char], from: usize, word: &[char]) -> Option<usize> {
    let mut i = from;
    while i + word.len() <= chars.len() {
        if chars[i..i + word.len()] == *word
            && !(i > 0 && word_char(chars[i - 1]))
            && !chars.get(i + word.len()).is_some_and(|c| word_char(*c))
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn quoted_ends(chars: &[char], open: usize) -> usize {
    let mut i = open + 1;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '"' => return i + 1,
            _ => i += 1,
        }
    }
    chars.len()
}

fn raw_ends(chars: &[char], at: usize) -> Option<usize> {
    let mut i = at + 1;
    let mut hashes = 0usize;
    while chars.get(i) == Some(&'#') {
        hashes += 1;
        i += 1;
    }
    if chars.get(i) != Some(&'"') {
        return None;
    }
    i += 1;
    while i < chars.len() {
        if chars[i] == '"' && (1..=hashes).all(|k| chars.get(i + k) == Some(&'#')) {
            return Some(i + 1 + hashes);
        }
        i += 1;
    }
    Some(chars.len())
}

fn char_ends(chars: &[char], at: usize) -> Option<usize> {
    if chars.get(at + 1) == Some(&'\\') {
        let close = (at + 2..chars.len().min(at + 12)).find(|k| chars[*k] == '\'')?;
        return Some(close + 1);
    }
    if chars.get(at + 2) == Some(&'\'') {
        return Some(at + 3);
    }
    None
}

fn literal_ends(chars: &[char], at: usize) -> Option<usize> {
    let boundary = at == 0 || !word_char(chars[at - 1]);
    match chars[at] {
        '"' => Some(quoted_ends(chars, at)),
        '\'' => char_ends(chars, at),
        'r' if boundary => raw_ends(chars, at),
        'b' | 'c' if boundary && chars.get(at + 1) == Some(&'"') => Some(quoted_ends(chars, at + 1)),
        'b' | 'c' if boundary && chars.get(at + 1) == Some(&'r') => raw_ends(chars, at + 1),
        _ => None,
    }
}

pub fn code_mask(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let mut out = chars.clone();
    let mut i = 0;
    while i < chars.len() {
        let start = i;
        let end = if chars[i] == '/' && chars.get(i + 1) == Some(&'/') {
            Some(chars[i..].iter().position(|c| *c == '\n').map_or(chars.len(), |at| i + at))
        } else if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
            let mut depth = 1;
            i += 2;
            while i < chars.len() && depth > 0 {
                if chars[i] == '/' && chars.get(i + 1) == Some(&'*') { depth += 1; i += 2; }
                else if chars[i] == '*' && chars.get(i + 1) == Some(&'/') { depth -= 1; i += 2; }
                else { i += 1; }
            }
            Some(i)
        } else {
            literal_ends(&chars, i)
        };
        if let Some(end) = end {
            for c in &mut out[start..end] { if *c != '\n' { *c = ' '; } }
            i = end;
        } else { i += 1; }
    }
    out.into_iter().collect()
}
