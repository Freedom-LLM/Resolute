#![allow(dead_code)]

pub fn strip_test_blocks(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(at) = attribute_at_line_start(rest) {
        out.push_str(&rest[..at]);
        let after = &rest[at..];
        let brace = after.find('{');
        let semicolon = after.find(';');
        let taken = match (brace, semicolon) {
            (Some(brace), semicolon) if semicolon.is_none_or(|end| brace < end) => {
                match matching_brace(&after[brace..]) {
                    Some(end) => brace + end,
                    None => after.len(),
                }
            }
            (_, Some(end)) => end + 1,
            _ => after.len(),
        };
        for _ in after[..taken].matches('\n') {
            out.push('\n');
        }
        rest = &after[taken..];
    }
    out.push_str(rest);
    out
}

const NOT_IN_A_RELEASE: [&str; 2] = ["#[cfg(test)]", "#[cfg(any(test, debug_assertions))]"];

fn attribute_at_line_start(src: &str) -> Option<usize> {
    NOT_IN_A_RELEASE
        .iter()
        .filter_map(|attribute| attribute_named_at_line_start(src, attribute))
        .min()
}

fn attribute_named_at_line_start(src: &str, attribute: &str) -> Option<usize> {
    let mut from = 0usize;
    while let Some(found) = src[from..].find(attribute) {
        let at = from + found;
        let line_began = src[..at].rfind('\n').map(|end| end + 1).unwrap_or(0);
        if src[line_began..at].chars().all(char::is_whitespace) && !names_a_parameter(&src[at + attribute.len()..]) {
            return Some(at);
        }
        from = at + attribute.len();
    }
    None
}

fn names_a_parameter(after: &str) -> bool {
    let rest = after.trim_start();
    let rest = rest.strip_prefix("mut ").map_or(rest, str::trim_start);
    let name_ends = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(rest.len());
    let rest = rest[name_ends..].trim_start();
    name_ends > 0 && rest.starts_with(':') && !rest.starts_with("::")
}

fn matching_brace(src: &str) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut depth = 0i64;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                let mut depth = 1usize;
                while i < bytes.len() && depth > 0 {
                    match (bytes[i], bytes.get(i + 1)) {
                        (b'/', Some(b'*')) => {
                            depth += 1;
                            i += 2;
                        }
                        (b'*', Some(b'/')) => {
                            depth -= 1;
                            i += 2;
                        }
                        _ => i += 1,
                    }
                }
                i = i.min(bytes.len());
            }
            b'r' if raw_string_opens(bytes, i).is_some() => {
                let hashes = raw_string_opens(bytes, i).expect("just measured");
                i += 1 + hashes + 1;
                let close: Vec<u8> = std::iter::once(b'"')
                    .chain(std::iter::repeat_n(b'#', hashes))
                    .collect();
                {
                    let end = find_from(bytes, i, &close)?;
                    i = end + close.len()
                }
            }
            b'\'' if char_literal_ends(bytes, i).is_some() => {
                i = char_literal_ends(bytes, i).expect("just measured");
            }
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i += 1;
            }
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth -= 1;
                i += 1;
                if depth <= 0 {
                    return Some(i);
                }
            }
            _ => i += 1,
        }
    }
    None
}

fn raw_string_opens(bytes: &[u8], at: usize) -> Option<usize> {
    if bytes.get(at) != Some(&b'r') {
        return None;
    }
    if at > 0 && (bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_') {
        return None;
    }
    let mut hashes = 0usize;
    while bytes.get(at + 1 + hashes) == Some(&b'#') {
        hashes += 1;
    }
    (bytes.get(at + 1 + hashes) == Some(&b'"')).then_some(hashes)
}

fn char_literal_ends(bytes: &[u8], at: usize) -> Option<usize> {
    if bytes.get(at) != Some(&b'\'') {
        return None;
    }
    if bytes.get(at + 1) == Some(&b'\\') {
        let mut i = at + 2;
        while i < bytes.len() && bytes[i] != b'\'' {
            i += 1;
        }
        return (i < bytes.len()).then_some(i + 1);
    }
    (bytes.get(at + 2) == Some(&b'\'')).then_some(at + 3)
}

fn find_from(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || from >= bytes.len() {
        return None;
    }
    (from..=bytes.len().saturating_sub(needle.len()))
        .find(|start| &bytes[*start..*start + needle.len()] == needle)
}


const NOT_A_CALLEE: [&str; 36] = [
    "as", "async", "await", "box", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "false", "fn", "for", "if",
    "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "trait",
    "type", "unsafe", "where", "while",
];

fn identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn joins_a_call(before: &[u8], gap: &[u8], after: &[u8]) -> bool {
    let Some(&last) = before.last() else { return false };
    let next = after.first().copied();
    let word_began = before.iter().rposition(|byte| !identifier_byte(*byte)).map_or(0, |at| at + 1);
    let word = std::str::from_utf8(&before[word_began..]).unwrap_or_default();
    let a_callee = identifier_byte(last) && !NOT_A_CALLEE.contains(&word);
    let a_path_continues = after.starts_with(b"::") && (identifier_byte(last) || last == b'>');
    let a_path_resumes = before.ends_with(b"::") && next.is_some_and(identifier_byte);
    let a_method_follows = after.starts_with(b".") && !after.starts_with(b"..") && (identifier_byte(last) || last == b')') && !gap.contains(&b'\n');
    let a_method_resumes = before.ends_with(b".") && !before.ends_with(b"..") && next.is_some_and(identifier_byte);
    (a_callee && next == Some(b'(')) || a_path_continues || a_path_resumes || a_method_follows || a_method_resumes
}

pub fn calls_on_one_line(src: &str) -> String {
    let masked = code_only(src);
    let code = masked.as_bytes();
    let bytes = src.as_bytes();
    let blank = |at: usize| code[at].is_ascii_whitespace() && bytes[at].is_ascii_whitespace();
    let mut out = Vec::with_capacity(bytes.len());
    let mut held_newlines = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        if !blank(i) {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        let end = (i..bytes.len()).find(|at| !blank(*at)).unwrap_or(bytes.len());
        if joins_a_call(&code[..i], &bytes[i..end], &code[end..]) {
            held_newlines += bytes[i..end].iter().filter(|byte| **byte == b'\n').count();
        } else {
            for &byte in &bytes[i..end] {
                if byte == b'\n' {
                    out.extend(std::iter::repeat_n(b'\n', held_newlines));
                    held_newlines = 0;
                }
                out.push(byte);
            }
        }
        i = end;
    }
    out.extend(std::iter::repeat_n(b'\n', held_newlines));
    String::from_utf8(out).expect("only whitespace between code bytes was removed")
}

pub fn code_only(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out = bytes.to_vec();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        let end = match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                Some(bytes[i..].iter().position(|byte| *byte == b'\n').map_or(bytes.len(), |end| i + end))
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let mut depth = 1;
                i += 2;
                while i < bytes.len() && depth > 0 {
                    if bytes.get(i..i + 2) == Some(b"/*") {
                        depth += 1;
                        i += 2;
                    } else if bytes.get(i..i + 2) == Some(b"*/") {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                Some(i)
            }
            b'r' if raw_string_opens(bytes, i).is_some() => {
                let hashes = raw_string_opens(bytes, i).unwrap();
                let close: Vec<u8> = std::iter::once(b'"').chain(std::iter::repeat_n(b'#', hashes)).collect();
                Some(find_from(bytes, i + hashes + 2, &close).map_or(bytes.len(), |end| end + close.len()))
            }
            b'\'' => char_literal_ends(bytes, i),
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                Some((i + 1).min(bytes.len()))
            }
            _ => None,
        };
        if let Some(end) = end {
            for byte in &mut out[start..end] {
                if *byte != b'\n' { *byte = b' '; }
            }
            i = end;
        } else {
            i += 1;
        }
    }
    String::from_utf8(out).expect("only complete literals and comments were masked")
}
