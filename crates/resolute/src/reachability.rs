use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const EXEMPT: &[(&str, &str)] = &[
    (
        "tools::extract",
        "The document readers. tools/exec.rs declares the module with #[path = \"extract/mod.rs\"] and Read calls it there (exec.rs read: extract::identify, bytes, extract); this walk maps modules by their parent's file and cannot see a #[path] declaration.",
    ),
    (
        "tools::extract::amplification",
        "The amplification gates for the document readers. It is #[cfg(test)] in tools/extract/mod.rs, and nothing in the product may call it.",
    ),
    (
        "acceptance",
        "The acceptance battery is driven by tests/acceptance_gates.rs and the \
         release process, neither of which this walk can see - it reads src/ only.",
    ),
    (
        "storage::scratch",
        "Test support, #[doc(hidden)], linked out of the release binary.",
    ),
    (
        "reachability",
        "This gate. It is #[cfg(test)] and nothing in the product may call it.",
    ),
];

const PENDING_WIRING: &[(&str, &str)] = &[];

const PENDING_CEILING: usize = 0;

const UNCALLED: &[(&str, &str)] = &[];

const UNCALLED_CEILING: usize = 0;

const TESTED_BUT_UNUSED_CEILING: usize = 16;

fn src_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

const UNWALKED: &str = "UNWALKED";
const REVIEWED: &str = "REVIEWED";
const OPEN: &str = "OPEN";

const REVIEW_STATES: &[(&str, &str, &str, &str)] = &[
    (
        "run_on_ticket",
        "tools/exec.rs",
        REVIEWED,
        "Integration test adapter: tests/common/ordinary_call.rs, pending_accounting_gate and \
         default_call_limits_are_notices_gate call the ticketed dispatcher without a prepared \
         submit expectation. Product dispatch calls run_on_ticket_checked with its captured \
         review. External integration tests link the library, so cfg(test) would hide this adapter.",
    ),
    (
        "of_this_operator",
        "storage/mod.rs",
        REVIEWED,
        "Test support: integration tests name the account's default data root with it. Product code \
         asks try_of_this_operator or the root the process holds, so an account with no resolvable home is \
         an error there and never a panic.",
    ),
    (
        "with_executable",
        "security/door_server.rs",
        REVIEWED,
        "Test support for the integration tests that drive a background tool through \
         the library: the egress door re-executes the running binary, which in such a \
         test is the test runner, so tests/common/background.rs binds the Resolute \
         executable for its own thread. It cannot be `#[cfg(test)]`, because those \
         callers link the library as an external crate; it is compiled only under \
         debug_assertions, takes no environment variable, and a release binary always \
         re-executes /proc/self/exe.",
    ),
    (
        "budget_check",
        "agents/access.rs",
        REVIEWED,
        "The rule for a caller that can state what the next turn will cost, and none \
         can: a turn's cost is known only once the provider reports it. The product \
         asks `over_limit` from what has already been spent.",
    ),
    (
        "clears_launch",
        "acceptance/checklist.rs",
        REVIEWED,
        "The caller is the acceptance battery under `tests/`, and this walk reads \
         `src/` only. A product that asked itself at runtime whether it ships would \
         be reporting its own opinion of itself.",
    ),
    (
        "evaluate",
        "acceptance/checklist.rs",
        REVIEWED,
        "The acceptance battery under `tests/` is the caller, for the reason on \
         `clears_launch`.",
    ),
    (
        "exhausted",
        "setup/prompt.rs",
        REVIEWED,
        "`Scripted` is a fixture type kept in `src/` so several modules can share it, \
         and this is its control: the product must never call it. Every wizard test \
         asserts it, so one unused scripted answer turns that test red.",
    ),
    (
        "is_putty_safe",
        "cli/ui/term.rs",
        REVIEWED,
        "A predicate about output. The product emits safe characters rather than \
         checking itself at runtime, and filtering the screen through it would apply \
         the laundering reserved for model output to the program's own copy.",
    ),
    (
        "area_of",
        "acceptance/checklist.rs",
        REVIEWED,
        "Nothing calls it in `src/` or in the acceptance battery. The mapping is held \
         as data for the checklist and for a reader to consult, and which area a \
         component belongs to changes nothing the product does.",
    ),
    (
        "may_disclose",
        "security/disclosure.rs",
        REVIEWED,
        "The same reasoning as `overdue`, on the same `DISCLOSURE_DEADLINE_DAYS` that \
         SECURITY.md publishes.",
    ),
    (
        "may_read",
        "sandbox/manifest.rs",
        REVIEWED,
        "`tools::paths::normalize` refuses a path argument outside the project root \
         before permissions are consulted at all, so the pair is redundant for every \
         tool that takes a path; a command string is handled by \
         `classifier::literal_write_targets`. They stay because they are the \
         manifest's own declaration read back, and the manifest is what a \
         third-party tool author writes.",
    ),
    (
        "may_write",
        "sandbox/manifest.rs",
        REVIEWED,
        "For the reason set out on `may_read`: the two are one decision.",
    ),
    (
        "overdue",
        "security/disclosure.rs",
        REVIEWED,
        "The timeline governs a vulnerability report and none exist yet. The numbers \
         it enforces are the ones SECURITY.md publishes, so the promise and the \
         arithmetic that checks it cannot drift.",
    ),
    (
        "release_target",
        "install/requirements.rs",
        REVIEWED,
        "No product caller and there should not be one: update checking is \
         informational, with no auto-update and no silent downloads, so nothing in \
         the binary fetches an artifact. The installer script and the release tooling \
         name one and neither is Rust. `None` is load-bearing: it means no binary \
         ships for that machine.",
    ),
    (
        "request_shutdown",
        "daemon/mod.rs",
        REVIEWED,
        "A test affordance. Shutdown is driven by SIGTERM, SIGINT and SIGQUIT and \
         nothing in the product asks for it in-process; this is the only way an \
         integration test can drive the sequence without signaling its own runner. \
         It cannot be `#[cfg(test)]`, because those callers link the library as an \
         external crate.",
    ),
    (
        "requires_signature",
        "security/signing.rs",
        REVIEWED,
        "The caller is the release-signing suite. Nothing at runtime chooses which \
         artifacts need a signature. The release scripts do, and this is the list \
         they are checked against.",
    ),
    (
        "network_isolation_available",
        "sandbox/netns.rs",
        REVIEWED,
        "The product does not ask whether a namespace is available; it asks what \
         the holder met and reads that. This is the host predicate the enforcement \
         gates ask before they decide whether they can measure, and asking it \
         through the product's own path would fork a holder to answer a question \
         about whether a holder can be forked.",
    ),
    (
        "vector",
        "security/threat.rs",
        REVIEWED,
        "The document is generated from the whole table, so nothing at runtime \
         looks a row up by name. The escape ledger does, to prove every vector it \
         attacks is a vector the threat model still carries.",
    ),
    (
        "undo_one",
        "session/history.rs",
        REVIEWED,
        "The undo the gates drive with nothing expected. The product undoes through \
         the same body with what each file is expected to hold right before it is \
         written, so a change landing between the check and the write is refused; \
         this entry point is that body with no expectation, for the suites that \
         build a log by hand. It cannot be `#[cfg(test)]`, because those callers \
         link the library as an external crate.",
    ),
    (
        "terminal_size",
        "daemon/registry.rs",
        REVIEWED,
        "The session's size is drawn into what every client sees and is not a \
         readout of its own, so nothing in the product asks for it. A resize from a \
         client that does not hold control must change nothing, and the page-door \
         gate needs to read the size to say that it did not.",
    ),
    (
        "input_the_daemon_composed",
        "daemon/registry.rs",
        REVIEWED,
        "Queues a line nobody sent. The product queues every line for whoever asked \
         for it: a page's own connection, or the operator's name through \
         `input_the_daemon_composed_by`, so the line is recorded as theirs and a \
         page's line is checked again at its level when it lands. Tests use it to \
         drive a session's turn directly.",
    ),
];

fn review_state(name: &str, file: &str) -> &'static str {
    let Ok(raw) = std::fs::read_to_string(src_root().join(file)) else {
        return UNWALKED;
    };
    if !declares_public_fn(name, &raw) {
        return UNWALKED;
    }
    REVIEW_STATES
        .iter()
        .find(|(n, f, ..)| *n == name && *f == file)
        .map(|(_, _, state, _)| *state)
        .unwrap_or(UNWALKED)
}

fn declares_public_fn(name: &str, raw: &str) -> bool {
    raw.lines().any(|line| {
        let trimmed = line.trim_start();
        if !trimmed.starts_with("pub fn ") && !trimmed.starts_with("pub const fn ") {
            return false;
        }
        let after = trimmed
            .trim_start_matches("pub ")
            .trim_start_matches("const ");
        let declared: String = after["fn ".len()..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        declared == name
    })
}

fn ambiguous_listing() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("reachability-ambiguous-names.txt")
}

fn build_dir() -> Option<PathBuf> {
    Path::new(env!("OUT_DIR"))
        .ancestors()
        .find(|dir| dir.join("CACHEDIR.TAG").exists())
        .map(Path::to_path_buf)
}

pub(crate) fn strip_test_blocks(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(at) = attribute_at_line_start(rest) {
        out.push_str(&rest[..at]);
        let after = &rest[at..];
        let brace = after.find('{');
        let semicolon = after.find(';');
        let taken = match (test_only_field_end(after), brace, semicolon) {
            (Some(end), _, _) => end,
            (None, Some(brace), semicolon) if semicolon.is_none_or(|end| brace < end) => {
                match matching_brace(&after[brace..]) {
                    Some(end) => brace + end,
                    None => after.len(),
                }
            }
            (None, _, Some(end)) => end + 1,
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

fn test_only_field_end(after: &str) -> Option<usize> {
    let bytes = after.as_bytes();
    let skip_space = |mut at: usize| {
        while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
            at += 1;
        }
        at
    };
    let mut at = skip_space(after.find(']')? + 1);
    while after[at..].starts_with("#[") {
        at = skip_space(at + after[at..].find(']')? + 1);
    }
    if after[at..].starts_with("pub") && !bytes.get(at + 3).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_') {
        at += 3;
        if bytes.get(at) == Some(&b'(') {
            at += after[at..].find(')')? + 1;
        }
        at = skip_space(at);
    }
    let mut name_end = at;
    while bytes.get(name_end).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_') {
        name_end += 1;
    }
    let name = &after[at..name_end];
    let keyword = ["let", "fn", "struct", "enum", "impl", "mod", "use", "const", "static", "type", "trait", "macro_rules", "extern", "unsafe", "async", "pub"];
    if name.is_empty() || name.as_bytes()[0].is_ascii_digit() || keyword.contains(&name) {
        return None;
    }
    let colon = after[name_end..].trim_start();
    if !colon.starts_with(':') || colon.starts_with("::") {
        return None;
    }
    let generic_opens = |at: usize| {
        let mut start = at;
        while start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
            start -= 1;
        }
        let names_a_type = start < at && bytes[start].is_ascii_uppercase() && bytes[start..at].iter().any(u8::is_ascii_lowercase);
        let turbofish = at > 1 && start == at && bytes[at - 1] == b':' && bytes[at - 2] == b':';
        let higher_ranked = &after[start..at] == "for";
        (names_a_type || turbofish || higher_ranked) && bytes.get(at + 1) != Some(&b'=')
    };
    let a_field_starts_on_the_next_line = |from: usize| {
        let Some(line_end) = after[from..].find('\n') else { return false };
        if !after[from..from + line_end].trim().is_empty() {
            return false;
        }
        let next = after[from + line_end..].trim_start();
        let name_len = next.bytes().take_while(|b| b.is_ascii_alphanumeric() || *b == b'_').count();
        let following = next[name_len..].trim_start();
        next.starts_with("#[") || next.starts_with('}') || (name_len > 0 && following.starts_with(':') && !following.starts_with("::"))
    };
    let mut open: Vec<u8> = Vec::new();
    let mut i = name_end;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                i += after[i..].find('\n').unwrap_or(bytes.len() - i);
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i = block_comment_end(bytes, i);
                continue;
            }
            b'r' if raw_string_opens(bytes, i).is_some() => {
                let hashes = raw_string_opens(bytes, i).expect("just measured");
                let close: Vec<u8> = std::iter::once(b'"')
                    .chain(std::iter::repeat_n(b'#', hashes))
                    .collect();
                i = find_from(bytes, i + hashes + 2, &close)? + close.len();
                continue;
            }
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'\'' if char_literal_ends(bytes, i).is_some() => {
                i = char_literal_ends(bytes, i).expect("just measured") - 1;
            }
            b'(' | b'[' | b'{' => open.push(bytes[i]),
            b'<' if generic_opens(i) => open.push(b'<'),
            b'>' if open.last() == Some(&b'<') && !matches!(bytes[i - 1], b'-' | b'=') => {
                open.pop();
            }
            b')' | b']' | b'}' if !open.is_empty() => {
                while open.pop() == Some(b'<') {}
            }
            b'}' => return Some(i),
            b',' if open.is_empty() => return Some(i + 1),
            b',' if open.iter().all(|opened| *opened == b'<') && a_field_starts_on_the_next_line(i + 1) => return Some(i + 1),
            b';' => return None,
            _ => {}
        }
        i += 1;
    }
    None
}

fn attribute_at_line_start(src: &str) -> Option<usize> {
    let mut from = 0usize;
    while let Some(found) = src[from..].find("#[cfg(test)]") {
        let at = from + found;
        let line_began = src[..at].rfind('\n').map(|end| end + 1).unwrap_or(0);
        if src[line_began..at].chars().all(char::is_whitespace) {
            return Some(at);
        }
        from = at + "#[cfg(test)]".len();
    }
    None
}

fn block_comment_end(bytes: &[u8], at: usize) -> usize {
    let mut i = at + 2;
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
    i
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
                i = block_comment_end(bytes, i);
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
    let start = if at > 0 && matches!(bytes[at - 1], b'b' | b'c') {
        at - 1
    } else {
        at
    };
    if start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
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

fn char_width(src: &str, i: usize) -> usize {
    src[i..].chars().next().map_or(1, char::len_utf8)
}

fn char_literal_end(src: &str, at: usize) -> Option<usize> {
    let b = src.as_bytes();
    let mut i = at + 1;
    if b.get(i) == Some(&b'\\') {
        i += 1;
        if b.get(i) == Some(&b'u') && b.get(i + 1) == Some(&b'{') {
            i += src[i..].find('}')? + 1;
        } else {
            i += 1;
        }
    } else {
        if i >= b.len() {
            return None;
        }
        i += char_width(src, i);
    }
    (b.get(i) == Some(&b'\'')).then_some(i + 1)
}

fn strip_comments(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = block_comment_end(b, i);
            }
            b'\'' => match char_literal_end(src, i) {
                Some(end) => i = end,
                None => {
                    let start = i;
                    i += char_width(src, i);
                    out.push_str(&src[start..i]);
                }
            },
            b'r' if matches!(b.get(i + 1), Some(&b'"') | Some(&b'#')) => {
                let mut hashes = 0usize;
                let mut j = i + 1;
                while b.get(j) == Some(&b'#') {
                    hashes += 1;
                    j += 1;
                }
                if b.get(j) != Some(&b'"') {
                    let start = i;
                    i += char_width(src, i);
                    out.push_str(&src[start..i]);
                    continue;
                }
                j += 1;
                let close: String = std::iter::once('"')
                    .chain(std::iter::repeat_n('#', hashes))
                    .collect();
                match src[j..].find(&close) {
                    Some(k) => i = j + k + close.len(),
                    None => i = src.len(),
                }
            }
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { char_width(src, i) };
                }
                i = (i + 1).min(src.len());
                while i < src.len() && !src.is_char_boundary(i) {
                    i += 1;
                }
            }
            _ => {
                let start = i;
                i += char_width(src, i);
                out.push_str(&src[start..i]);
            }
        }
    }
    out
}

fn flatten_use_trees(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.lines() {
        let trimmed = line.trim_start();
        if let Some(open) = trimmed.find('{')
            && trimmed.starts_with("use ")
            && let Some(close) = trimmed.rfind('}')
            && close > open
        {
            let prefix = &trimmed[4..open];
            for item in trimmed[open + 1..close].split(',') {
                let item = item.trim().trim_start_matches("self").trim();
                if item.is_empty() {
                    continue;
                }
                out.push_str(prefix);
                out.push_str(item);
                out.push('\n');
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn modules() -> &'static BTreeSet<String> {
    static ALL: OnceLock<BTreeSet<String>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut found = BTreeSet::new();
        let root = src_root();
        let mut stack = vec![(root.clone(), String::new())];
        while let Some((dir, prefix)) = stack.pop() {
            let Ok(listing) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in listing.flatten() {
                let path = entry.path();
                let name = path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                if path.is_dir() {
                    let qualified = if prefix.is_empty() {
                        name.clone()
                    } else {
                        format!("{prefix}::{name}")
                    };
                    found.insert(qualified.clone());
                    stack.push((path, qualified));
                } else if path.extension().is_some_and(|e| e == "rs")
                    && name != "mod"
                    && name != "lib"
                    && name != "main"
                {
                    let qualified = if prefix.is_empty() {
                        name.clone()
                    } else {
                        format!("{prefix}::{name}")
                    };
                    found.insert(qualified);
                }
            }
        }
        found
    })
}

fn stripped_product_sources() -> &'static Vec<(String, String)> {
    static SOURCES: OnceLock<Vec<(String, String)>> = OnceLock::new();
    SOURCES.get_or_init(|| {
        let mut out = Vec::new();
        let mut stack = vec![src_root()];
        while let Some(dir) = stack.pop() {
            let Ok(listing) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in listing.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "rs")
                    && !path.file_name().is_some_and(|f| f == "reachability.rs")
                    && let Ok(raw) = std::fs::read_to_string(&path)
                {
                    let name = path
                        .strip_prefix(src_root())
                        .unwrap_or(&path)
                        .display()
                        .to_string();
                    out.push((name, strip_test_blocks(&strip_comments(&raw))));
                }
            }
        }
        out.sort();
        out
    })
}

fn all_sources() -> &'static Vec<String> {
    static SOURCES: OnceLock<Vec<String>> = OnceLock::new();
    SOURCES.get_or_init(|| {
        let mut out = Vec::new();
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut stack = vec![src_root(), manifest.join("tests")];
        while let Some(dir) = stack.pop() {
            let Ok(listing) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in listing.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "rs")
                    && !path.file_name().is_some_and(|f| f == "reachability.rs")
                    && let Ok(raw) = std::fs::read_to_string(&path)
                {
                    out.push(strip_comments(&raw));
                }
            }
        }
        out
    })
}

fn identifier_occurrences(source: &str, name: &str) -> (usize, usize) {
    let bytes = source.as_bytes();
    let is_ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let (mut total, mut definitions) = (0usize, 0usize);
    for (at, _) in source.match_indices(name) {
        if at > 0 && is_ident(bytes[at - 1]) {
            continue;
        }
        let after = at + name.len();
        if bytes.get(after).is_some_and(|c| is_ident(*c)) {
            continue;
        }
        total += 1;
        if source[..at].trim_end().ends_with("fn") {
            definitions += 1;
        }
    }
    (total, definitions)
}

fn stripped_module_source(raw: &str) -> String {
    flatten_use_trees(&strip_comments(&strip_test_blocks(raw)))
}

fn reference_graph() -> &'static BTreeMap<String, BTreeSet<String>> {
    static GRAPH: OnceLock<BTreeMap<String, BTreeSet<String>>> = OnceLock::new();
    GRAPH.get_or_init(|| {
        let known = modules();
        let mut graph: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let root = src_root();
        let mut files = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(listing) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in listing.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    if path.file_name().is_some_and(|f| f == "reachability.rs") {
                        continue;
                    }
                    files.push(path);
                }
            }
        }

        for file in files {
            let Ok(raw) = std::fs::read_to_string(&file) else {
                continue;
            };
            let owner = owning_module(&file, &root);
            let src = stripped_module_source(&raw);
            let referenced = graph.entry(owner.clone()).or_default();
            for chain in path_chains(&src) {
                for resolved in resolve(&chain, &owner) {
                    let parts: Vec<&str> = resolved.split("::").collect();
                    for n in 1..=parts.len() {
                        let candidate = parts[..n].join("::");
                        if known.contains(&candidate) {
                            referenced.insert(candidate);
                        }
                    }
                }
            }
        }
        graph
    })
}

fn owning_module(file: &Path, root: &Path) -> String {
    let rel = file.strip_prefix(root).unwrap_or(file);
    let mut parts: Vec<String> = rel
        .parent()
        .map(|p| {
            p.components()
                .map(|c| c.as_os_str().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default();
    let stem = file
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    if stem != "mod" && stem != "lib" && stem != "main" {
        parts.push(stem);
    }
    parts.join("::")
}

fn path_chains(src: &str) -> Vec<String> {
    let mut chains = Vec::new();
    let bytes = src.as_bytes();
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut i = 0;
    while i < bytes.len() {
        if !ident(bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len()
            && (ident(bytes[i]) || (bytes[i] == b':' && bytes.get(i + 1) == Some(&b':')))
        {
            if bytes[i] == b':' {
                i += 2;
            } else {
                i += 1;
            }
        }
        let chain = &src[start..i];
        if chain.contains("::") {
            chains.push(chain.to_string());
        }
    }
    chains
}

fn resolve(chain: &str, owner: &str) -> Vec<String> {
    let owner_parts: Vec<&str> = if owner.is_empty() {
        Vec::new()
    } else {
        owner.split("::").collect()
    };
    let mut out = Vec::new();
    if let Some(rest) = chain
        .strip_prefix("crate::")
        .or_else(|| chain.strip_prefix("resolute::"))
    {
        out.push(rest.to_string());
    } else if let Some(rest) = chain.strip_prefix("self::") {
        out.push(format!("{owner}::{rest}"));
    } else if let Some(rest) = chain.strip_prefix("super::") {
        let up = owner_parts[..owner_parts.len().saturating_sub(1)].join("::");
        if up.is_empty() {
            out.push(rest.to_string());
        } else {
            out.push(format!("{up}::{rest}"));
        }
    } else {
        out.push(chain.to_string());
        if !owner.is_empty() {
            out.push(format!("{owner}::{chain}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn referenced_by_others() -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for (owner, refs) in reference_graph() {
            for target in refs {
                if target != owner && !owner.starts_with(&format!("{target}::")) {
                    out.insert(target.clone());
                }
            }
        }
        out
    }

    #[test]
    fn every_module_is_referenced_from_somewhere_else() {
        assert!(
            modules().len() > 100,
            "the walk found {} modules, so it is reading nothing and would \
             report every module accounted for",
            modules().len()
        );
        let reachable = referenced_by_others();
        let exempt: BTreeSet<&str> = EXEMPT.iter().map(|(m, _)| *m).collect();
        let pending: BTreeSet<&str> = PENDING_WIRING.iter().map(|(m, _)| *m).collect();

        let orphans: Vec<&String> = modules()
            .iter()
            .filter(|m| !reachable.contains(*m))
            .filter(|m| !exempt.contains(m.as_str()))
            .filter(|m| !pending.contains(m.as_str()))
            .collect();

        assert!(
            orphans.is_empty(),
            "these modules have no reference from any other module — each is dead \
             code, unwired work, or needs an EXEMPT entry with a reason:\n  {}",
            orphans
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join("\n  ")
        );
    }

    fn reachable_from_an_entry_point() -> BTreeSet<String> {
        let graph = reference_graph();
        let mut seeds: Vec<String> = graph
            .get("")
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .collect();
        seeds.extend(EXEMPT.iter().map(|(m, _)| (*m).to_string()));
        closure(graph, seeds)
    }

    fn closure(graph: &BTreeMap<String, BTreeSet<String>>, seeds: Vec<String>) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut queue = seeds;
        while let Some(module) = queue.pop() {
            if !seen.insert(module.clone()) {
                continue;
            }
            if let Some(refs) = graph.get(&module) {
                for target in refs {
                    if !seen.contains(target) {
                        queue.push(target.clone());
                    }
                }
            }
        }
        seen
    }

    #[test]
    fn every_module_is_reachable_from_an_entry_point() {
        assert!(
            modules().len() > 100,
            "the walk found {} modules, so it is reading nothing and would \
             report every module accounted for",
            modules().len()
        );
        let reachable = reachable_from_an_entry_point();
        let exempt: BTreeSet<&str> = EXEMPT.iter().map(|(m, _)| *m).collect();
        let pending: BTreeSet<&str> = PENDING_WIRING.iter().map(|(m, _)| *m).collect();

        let unreached: Vec<&String> = modules()
            .iter()
            .filter(|m| !reachable.contains(*m))
            .filter(|m| !exempt.contains(m.as_str()))
            .filter(|m| !pending.contains(m.as_str()))
            .collect();

        assert!(
            unreached.is_empty(),
            "these modules are named by something, but nothing that names them is \
             itself reachable from `lib.rs` or `main.rs` — a reference from dead \
             code is not a caller:\n  {}",
            unreached
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join("\n  ")
        );
    }

    #[test]
    fn a_ring_of_dead_modules_referencing_each_other_is_not_reachable() {
        let graph: BTreeMap<String, BTreeSet<String>> = [
            ("".to_string(), ["live".to_string()].into()),
            ("live".to_string(), ["live::child".to_string()].into()),
            ("live::child".to_string(), BTreeSet::new()),
            ("ring::a".to_string(), ["ring::b".to_string()].into()),
            ("ring::b".to_string(), ["ring::a".to_string()].into()),
        ]
        .into_iter()
        .collect();

        let reached = closure(&graph, vec!["live".to_string()]);
        assert!(reached.contains("live::child"));
        assert!(
            !reached.contains("ring::a") && !reached.contains("ring::b"),
            "a mutually-referencing pair reached from nowhere counted as \
             reachable: {reached:?}"
        );

        let named_by_others: BTreeSet<&String> = graph
            .iter()
            .flat_map(|(owner, refs)| refs.iter().filter(move |t| *t != owner))
            .collect();
        assert!(named_by_others.contains(&"ring::a".to_string()));
        assert!(named_by_others.contains(&"ring::b".to_string()));
    }

    fn public_function_declarations() -> Vec<(String, String)> {
        function_declarations("pub fn ")
    }

    fn function_declarations(prefix: &str) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for (file, src) in stripped_product_sources() {
            let mut rest = src.as_str();
            while let Some(at) = rest.find(prefix) {
                let is_public =
                    rest[..at].trim_end().ends_with("pub") || rest[..at].trim_end().ends_with(')');
                let after = &rest[at + prefix.len()..];
                let name: String = after
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                let wanted = if prefix == "pub fn " {
                    true
                } else {
                    !is_public
                };
                if !name.is_empty() && wanted {
                    out.push((name, file.clone()));
                }
                rest = after;
            }
        }
        out.sort();
        out
    }

    fn all_function_declarations() -> Vec<(String, String)> {
        let mut out = public_function_declarations();
        out.extend(function_declarations("fn "));
        out.sort();
        out
    }

    fn public_functions() -> Vec<(String, String)> {
        let mut out = public_function_declarations();
        out.dedup();
        out
    }

    fn function_bodies(src: &str) -> Vec<(String, usize, usize)> {
        let bytes = src.as_bytes();
        let is_ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
        let mut out = Vec::new();
        for (at, _) in src.match_indices("fn ") {
            if at > 0 && is_ident(bytes[at - 1]) {
                continue;
            }
            let name_starts = at + 3;
            let name_ends = src[name_starts..]
                .char_indices()
                .find(|(_, c)| !(c.is_ascii_alphanumeric() || *c == '_'))
                .map_or(bytes.len(), |(offset, _)| name_starts + offset);
            if name_ends == name_starts {
                continue;
            }
            let signature = &src[name_ends..];
            let (brace, semicolon) = (signature.find('{'), signature.find(';'));
            let Some(open) = brace.filter(|b| semicolon.is_none_or(|s| *b < s)) else {
                continue;
            };
            let body_starts = name_ends + open;
            let Some(body) = matching_brace(&src[body_starts..]) else {
                continue;
            };
            out.push((src[name_starts..name_ends].to_string(), body_starts, body_starts + body));
        }
        out
    }

    fn named_only_by_what_nothing_calls(sources: &[&str]) -> BTreeSet<String> {
        let bodies: Vec<Vec<(String, usize, usize)>> = sources.iter().map(|src| function_bodies(src)).collect();
        let names: BTreeSet<&str> = bodies.iter().flatten().map(|(name, _, _)| name.as_str()).collect();
        let mut callers: BTreeMap<String, Vec<Option<String>>> = BTreeMap::new();
        for (src, spans) in sources.iter().zip(&bodies) {
            let bytes = src.as_bytes();
            let is_ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
            let mut at = 0;
            while at < bytes.len() {
                if !is_ident(bytes[at]) || (at > 0 && is_ident(bytes[at - 1])) {
                    at += 1;
                    continue;
                }
                let starts = at;
                while at < bytes.len() && is_ident(bytes[at]) {
                    at += 1;
                }
                let token = &src[starts..at];
                if !names.contains(token) || src[..starts].trim_end().ends_with("fn") {
                    continue;
                }
                let enclosing = spans
                    .iter()
                    .filter(|(_, from, to)| *from <= starts && starts < *to)
                    .min_by_key(|(_, from, to)| to - from)
                    .map(|(name, _, _)| name.clone());
                callers.entry(token.to_string()).or_default().push(enclosing);
            }
        }
        let mut dead: BTreeSet<String> = callers.keys().cloned().collect();
        loop {
            let still: BTreeSet<String> = dead
                .iter()
                .filter(|name| {
                    callers[*name]
                        .iter()
                        .all(|caller| caller.as_ref().is_some_and(|caller| dead.contains(caller)))
                })
                .cloned()
                .collect();
            if still.len() == dead.len() {
                return still;
            }
            dead = still;
        }
    }

    #[test]
    fn two_functions_that_only_name_each_other_are_not_called() {
        let source = "fn main() { live(); }\n\
                      pub fn live() { helper(1); }\n\
                      fn helper(n: u8) -> u8 { n }\n\
                      pub fn ring_a() { ring_b(); }\n\
                      pub fn ring_b() { if false { ring_a(); } }\n\
                      pub fn only_from_a_ring() -> u8 { 3 }\n\
                      fn ring_c() -> u8 { only_from_a_ring() + ring_d() }\n\
                      fn ring_d() -> u8 { ring_c() }\n\
                      static TABLE: fn() = live;\n";
        let dead = named_only_by_what_nothing_calls(&[source]);
        for name in ["ring_a", "ring_b", "only_from_a_ring", "ring_c", "ring_d"] {
            assert!(dead.contains(name), "`{name}` is named only by code nothing calls and was taken as called: {dead:?}");
        }
        for name in ["live", "helper"] {
            assert!(!dead.contains(name), "`{name}` is called from live code and was taken as dead: {dead:?}");
        }
    }

    #[test]
    fn no_public_function_is_named_only_by_code_nothing_calls() {
        let sources: Vec<&str> = stripped_product_sources().iter().map(|(_, src)| src.as_str()).collect();
        let bodies: usize = sources.iter().map(|src| function_bodies(src).len()).sum();
        assert!(bodies > 2000, "the walk found {bodies} function bodies, so it is reading nothing");
        let public: BTreeSet<String> = public_functions().into_iter().map(|(name, _)| name).collect();
        let listed: BTreeSet<&str> = UNCALLED.iter().map(|(f, _)| *f).collect();
        let dead: Vec<String> = named_only_by_what_nothing_calls(&sources)
            .into_iter()
            .filter(|name| public.contains(name) && !listed.contains(name.as_str()))
            .collect();
        assert!(
            dead.is_empty(),
            "these `pub fn` are named in the product only inside functions that nothing \
             live calls, so naming them is not calling them:\n  {}",
            dead.join("\n  ")
        );
    }

    #[test]
    fn every_public_function_is_called_by_the_product() {
        let sources = stripped_product_sources();
        assert!(
            sources.len() > 100,
            "the walk read {} source files, so it is reading nothing and would \
             report every public function called",
            sources.len()
        );
        assert!(
            public_functions().len() > 200,
            "the scan found {} public functions, so it is reading nothing and \
             would report none of them dead",
            public_functions().len()
        );
        let listed: BTreeSet<&str> = UNCALLED.iter().map(|(f, _)| *f).collect();

        let everywhere = all_sources();
        let mut dead: Vec<String> = Vec::new();
        let mut tested_only: Vec<String> = Vec::new();
        for (name, file) in public_functions() {
            let (total, definitions) = sources
                .iter()
                .map(|(_, src)| identifier_occurrences(src, &name))
                .fold((0, 0), |(a, b), (t, d)| (a + t, b + d));
            if total > definitions {
                continue;
            }
            let (anywhere, defined) = everywhere
                .iter()
                .map(|src| identifier_occurrences(src, &name))
                .fold((0, 0), |(a, b), (t, d)| (a + t, b + d));
            if anywhere > defined {
                tested_only.push(format!(
                    "{:<10} {name}  ({file})",
                    review_state(&name, &file)
                ));
                continue;
            }
            if !listed.contains(name.as_str()) {
                dead.push(format!("{name}  ({file})"));
            }
        }

        assert!(
            dead.is_empty(),
            "these are `pub fn` and NOTHING names one — not the product, not a \
             unit test, not an integration suite. Each is dead code or work built \
             ahead of everything that would use it:\n  {}",
            dead.join("\n  ")
        );

        let listing = build_dir()
            .expect("cargo's build directory should be an ancestor of OUT_DIR")
            .join("tested-but-unused.txt");
        std::fs::write(&listing, format!("{}\n", tested_only.join("\n"))).unwrap_or_else(|err| {
            panic!(
                "the debt list is the work queue and could not be written to {}: {err}",
                listing.display()
            )
        });

        assert!(
            tested_only.len() <= TESTED_BUT_UNUSED_CEILING,
            "{} public functions are called only from tests, above the \
             reviewed ceiling of {TESTED_BUT_UNUSED_CEILING}. Some of these are the \
             doctrine-predicate idiom and belong here; some are built-and-uncalled \
             work. The number may only go down. The full list was just written to \
             {}.",
            tested_only.len(),
            listing.display()
        );

        let unwalked: Vec<&String> = tested_only
            .iter()
            .filter(|row| row.starts_with(UNWALKED))
            .collect();
        assert!(
            unwalked.is_empty(),
            "these are called only by tests and carry no reason why:\n  {}\n\n\
             Each is either work built ahead of its caller, a doctrine predicate \
             nobody has asked who would want the answer to, or code to delete. \
             Decide which, and add a row to `REVIEW_STATES` at the top of this \
             file: `REVIEWED` for a settled one, `OPEN` for one that is waiting on \
             a decision somebody still owes. The reason goes in the row. The list \
             is at {}.",
            unwalked
                .iter()
                .map(|r| r.as_str())
                .collect::<Vec<&str>>()
                .join("\n  "),
            listing.display()
        );
    }

    #[test]
    fn the_names_this_walk_cannot_answer_for_are_listed() {
        let mut by_name: std::collections::BTreeMap<String, Vec<String>> =
            std::collections::BTreeMap::new();
        for (name, file) in all_function_declarations() {
            by_name.entry(name).or_default().push(file);
        }
        let public: std::collections::BTreeSet<String> = public_function_declarations()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        let ambiguous: Vec<String> = by_name
            .iter()
            .filter(|(name, files)| files.len() > 1 && public.contains(name.as_str()))
            .map(|(name, files)| format!("{name}  ({})", files.join(", ")))
            .collect();

        let listing = ambiguous_listing();
        let published = std::fs::read_to_string(&listing).unwrap_or_default();
        let computed = format!("{}\n", ambiguous.join("\n"));
        if published != computed {
            let was: std::collections::BTreeSet<&str> = published.lines().collect();
            let now: std::collections::BTreeSet<&str> = computed.lines().collect();
            let added: Vec<&&str> = now.difference(&was).collect();
            let gone: Vec<&&str> = was.difference(&now).collect();
            panic!(
                "the blind-spot list moved. The walk cannot tell two functions of \
                 one name apart, so a dead one reads as called, and a name that \
                 joins this list is a decision somebody owes. Rename one of the \
                 pair, or review it and regenerate with\n  \
                 cargo test --lib regenerate_ambiguous_names -- --ignored\n\
                 added ({}):\n  {}\ngone ({}):\n  {}",
                added.len(),
                added
                    .iter()
                    .map(|line| **line)
                    .collect::<Vec<&str>>()
                    .join("\n  "),
                gone.len(),
                gone.iter()
                    .map(|line| **line)
                    .collect::<Vec<&str>>()
                    .join("\n  "),
            );
        }
    }

    #[test]
    #[ignore = "regenerates the committed blind-spot list; run it deliberately"]
    fn regenerate_ambiguous_names() {
        let mut by_name: std::collections::BTreeMap<String, Vec<String>> =
            std::collections::BTreeMap::new();
        for (name, file) in all_function_declarations() {
            by_name.entry(name).or_default().push(file);
        }
        let public: std::collections::BTreeSet<String> = public_function_declarations()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        let ambiguous: Vec<String> = by_name
            .iter()
            .filter(|(name, files)| files.len() > 1 && public.contains(name.as_str()))
            .map(|(name, files)| format!("{name}  ({})", files.join(", ")))
            .collect();
        std::fs::write(ambiguous_listing(), format!("{}\n", ambiguous.join("\n"))).unwrap();
    }

    #[test]
    fn nothing_listed_as_uncalled_is_already_called() {
        let sources = stripped_product_sources();
        let names: BTreeSet<String> = public_functions().into_iter().map(|(n, _)| n).collect();
        let mut settled = Vec::new();
        for (name, _) in UNCALLED {
            assert!(
                names.contains(*name),
                "UNCALLED names `{name}`, which is no longer a `pub fn`. Remove the entry."
            );
            let (total, definitions) = sources
                .iter()
                .map(|(_, src)| identifier_occurrences(src, name))
                .fold((0, 0), |(a, b), (t, d)| (a + t, b + d));
            if total > definitions {
                settled.push(*name);
            }
        }
        assert!(
            settled.is_empty(),
            "these have a caller now and must come off UNCALLED, with the ceiling \
             coming down with them: {settled:?}"
        );
    }

    #[test]
    fn the_uncalled_debt_does_not_grow() {
        assert_eq!(
            UNCALLED.len(),
            UNCALLED_CEILING,
            "UNCALLED has {} entries against a ceiling of {UNCALLED_CEILING}. The \
             list may only shrink, and the ceiling comes down with it.",
            UNCALLED.len()
        );
        for (name, reason) in UNCALLED {
            assert!(
                reason.len() > 20,
                "`{name}` needs a real reason, not `{reason}`"
            );
        }
    }

    #[test]
    fn a_longer_name_sharing_a_prefix_is_not_a_call() {
        let src = "fn check_size() {}\nfn other() { check_size_limit(); }\n";
        let (total, definitions) = identifier_occurrences(src, "check_size");
        assert_eq!(
            (total, definitions),
            (1, 1),
            "`check_size_limit` was counted as a call to `check_size`"
        );

        let called = "fn check_size() {}\nfn other() { check_size(); }\n";
        let (total, definitions) = identifier_occurrences(called, "check_size");
        assert!(
            total > definitions,
            "a real call was not seen, so the negative above proves nothing"
        );
    }

    #[test]
    fn the_three_review_states_are_read_off_the_table() {
        assert_eq!(
            review_state("overdue", "security/disclosure.rs"),
            REVIEWED,
            "a settled exemption reads as unwalked"
        );
        assert_eq!(
            review_state("record_classified", "session/live.rs"),
            UNWALKED,
            "an ordinary function with no marker is being excused by something"
        );
        assert_eq!(
            review_state("no_such_function_anywhere", "session/live.rs"),
            UNWALKED,
            "a name that does not exist must not be excused"
        );
        assert_eq!(
            review_state("overdue", "no/such/file.rs"),
            UNWALKED,
            "an unreadable file must not be excused"
        );
    }

    #[test]
    fn no_review_exemption_is_stale() {
        for (name, file, state, reason) in REVIEW_STATES {
            assert!(
                [REVIEWED, OPEN].contains(state),
                "{name} ({file}) carries the state {state:?}, which is not one a \
                 row may hold"
            );
            assert!(
                !reason.trim().is_empty(),
                "{name} ({file}) is excused and says nothing about why"
            );
            let raw = std::fs::read_to_string(src_root().join(file)).unwrap_or_else(|err| {
                panic!("{name} is excused in {file}, which cannot be read: {err}")
            });
            assert!(
                declares_public_fn(name, &raw),
                "{file} no longer declares `pub fn {name}`. Remove the row — an \
                 exemption that outlives what it excused hides the next one."
            );
        }
    }

    #[test]
    fn a_row_only_excuses_its_own_function_in_its_own_file() {
        const SUBJECT: &str = "pub fn subject() {}\n";
        const NEIGHBOR: &str = "pub fn other() {}\n";
        const PRIVATE: &str = "fn subject() {}\n";
        const PREFIXED: &str = "pub fn subject_of_a_longer_name() {}\n";

        assert!(
            declares_public_fn("subject", SUBJECT),
            "the declaration scan cannot see the function it is asked about, so \
             every row would read as stale"
        );
        assert!(
            !declares_public_fn("subject", NEIGHBOR),
            "a row is matching a file that declares a different function"
        );
        assert!(
            !declares_public_fn("subject", PRIVATE),
            "a private function is answering for a row about a public one"
        );
        assert!(
            !declares_public_fn("subject", PREFIXED),
            "a longer name sharing the prefix is answering for the row"
        );

        let rows = REVIEW_STATES
            .iter()
            .filter(|(n, f, ..)| *n == "may_read" && *f == "sandbox/manifest.rs")
            .count();
        assert_eq!(
            rows, 1,
            "a function is excused by more than one row, so which reason applies \
             depends on table order"
        );
    }

    #[test]
    fn no_exemption_is_stale() {
        let reachable = referenced_by_others();
        let known = modules();
        for (module, reason) in EXEMPT {
            assert!(
                known.contains(*module),
                "EXEMPT names `{module}`, which no longer exists. Remove the entry."
            );
            assert!(
                !reachable.contains(*module),
                "`{module}` is reachable now, so its exemption is stale — remove it. \
                 Reason given: {reason}"
            );
        }
    }

    #[test]
    fn nothing_pending_is_already_reachable() {
        let reachable = referenced_by_others();
        let settled: Vec<&str> = PENDING_WIRING
            .iter()
            .map(|(m, _)| *m)
            .filter(|m| reachable.contains(*m))
            .collect();
        assert!(
            settled.is_empty(),
            "these are wired now and must come off PENDING_WIRING, with the \
             ceiling coming down with them: {settled:?}"
        );
    }

    #[test]
    fn the_debt_does_not_grow() {
        assert_eq!(
            PENDING_WIRING.len(),
            PENDING_CEILING,
            "PENDING_WIRING has {} entries against a ceiling of {PENDING_CEILING}. \
             The list may only shrink, and the ceiling comes down with it.",
            PENDING_WIRING.len()
        );
        for (module, _) in PENDING_WIRING {
            assert!(modules().contains(*module), "`{module}` no longer exists");
        }
    }

    #[test]
    fn the_unit_is_a_qualified_module_path_not_a_directory() {
        let all = modules();
        assert!(
            all.contains("skills"),
            "top-level modules are still counted"
        );
        assert!(
            all.contains("skills::disclosure"),
            "submodules must be units in their own right"
        );
        assert!(
            all.iter().filter(|m| m.contains("::")).count() > 100,
            "the tree is mostly submodules; if this is small the walk is not descending"
        );
    }

    #[test]
    fn a_bare_stem_never_satisfies_a_qualified_path() {
        let owner = "cli";
        let resolved = resolve("security::disclosure", owner);
        assert!(resolved.contains(&"security::disclosure".to_string()));
        assert!(
            !resolved.contains(&"skills::disclosure".to_string()),
            "resolution must not invent a sibling"
        );
    }

    #[test]
    fn cfg_test_blocks_are_stripped_by_brace_matching() {
        let src = "fn live() { crate::a::b(); }\n\
                   #[cfg(test)]\nmod tests { use crate::only::in_tests; }\n\
                   fn also_live() { crate::c::d(); }\n";
        let stripped = strip_test_blocks(src);
        assert!(stripped.contains("crate::a::b"));
        assert!(
            stripped.contains("crate::c::d"),
            "code after a test block must survive — truncating at the marker is \
             how a live module reads as dead"
        );
        assert!(!stripped.contains("only::in_tests"));
    }

    #[test]
    fn a_test_only_field_ends_at_its_comma() {
        let src = "struct Door {\n    #[cfg(test)]\n    observed: Option<Arc<Map<A, B>>>,\n    #[cfg(test)]\n    pub(crate) hook: Box<dyn Fn(u8) -> u8>,\n    #[cfg(test)]\n    observed_bound: HashMap<Box<dyn for<'a> Fn(&'a u8)>, u8>,\n    listener: Listener,\n}\n\
                   impl Door {\n    fn new() -> Door { Door {\n        #[cfg(test)]\n        observed: None,\n        #[cfg(test)]\n        hook: wrap(\",}\", '}'),\n        #[cfg(test)]\n        observed_kind: match x { A => 1, B => 2 },\n        #[cfg(test)]\n        observed_less: a < b,\n        gauge: crate::e::f(),\n        #[cfg(test)]\n        observed_tight: a<b,\n        kept: crate::g::h(),\n        #[cfg(test)]\n        observed_shift: 1<<n,\n        held: crate::i::j(),\n        #[cfg(test)]\n        observed_parsed: s.parse::<Vec<u8>>(),\n        spare: crate::k::l(),\n        #[cfg(test)]\n        observed_limit: LIMIT<len,\n        within: crate::m::n(),\n        #[cfg(test)]\n        observed_const_shift: N<<2,\n        shifted: crate::o::p(),\n        #[cfg(test)]\n        observed_level: Level::Warn<level,\n        warned: crate::q::r(),\n        #[cfg(test)]\n        observed_flags: Flags<<2,\n        flagged: crate::s::t(),\n        #[cfg(test)]\n        observed_more: a > b && c >= d,\n        listener: crate::a::b(),\n    } }\n\
                   fn serve(&self) { crate::c::d(); }\n}\n";
        let stripped = strip_test_blocks(src);
        assert!(
            !stripped.contains("observed") && !stripped.contains("hook") && !stripped.contains("=> 2"),
            "the test-only fields must be gone: {stripped}"
        );
        assert!(
            stripped.contains("crate::a::b") && stripped.contains("crate::c::d") && stripped.contains("crate::e::f")
                && stripped.contains("crate::g::h") && stripped.contains("crate::i::j") && stripped.contains("crate::k::l")
                && stripped.contains("crate::m::n") && stripped.contains("crate::o::p")
                && stripped.contains("crate::q::r") && stripped.contains("crate::s::t"),
            "a test-only field must not take the code after it: {stripped}"
        );
        assert!(stripped.contains("listener: Listener"), "the next field must survive");
        assert!(!stripped.contains("u8>,"), "a higher-ranked bound must not end its field early: {stripped}");
    }

    #[test]
    fn test_only_field_literals_and_comments_do_not_add_module_references() {
        let live = "fn live() { crate::test_only::probe(); }";
        assert!(stripped_module_source(live).contains("crate::test_only::probe"));
        let mut leaked = Vec::new();
        let mut invalid = Vec::new();
        for initializer in [
            "crate::test_only::probe()",
            "','",
            "'}'",
            "'('",
            "b','",
            "b'}'",
            "b'('",
            "/* , */ crate::test_only::probe()",
            "/* outer /* nested */ , */ crate::test_only::probe()",
            "{ // },\n crate::test_only::probe() }",
            "r#\"\", crate::test_only::probe(), \"\"#",
            "br#\"\", crate::test_only::probe(), \"\"#",
            "cr#\"\", crate::test_only::probe(), \"\"#",
        ] {
            let raw = format!(
                "fn build() -> Door {{ Door {{\n    #[cfg(test)]\n    observed: {initializer},\n    listener: crate::live::serve(),\n}} }}\n"
            );
            syn::parse_file(&raw).unwrap_or_else(|error| panic!("{error}: {raw}"));
            let product = strip_test_blocks(&strip_comments(&raw));
            assert!(product.contains("crate::live::serve"), "{initializer}: {product}");
            let module = stripped_module_source(&raw);
            let fields = strip_test_blocks(&raw);
            for (route, stripped) in [("product", product), ("module", module), ("fields", fields)] {
                if let Err(error) = syn::parse_file(&stripped) {
                    invalid.push(format!("{route}: {initializer}: {error}: {stripped}"));
                }
                assert!(!stripped.contains("observed"), "{initializer}: {stripped}");
                assert!(stripped.contains("crate::live::serve"), "{initializer}: {stripped}");
                if stripped.contains("crate::test_only::probe") {
                    leaked.push((route, initializer));
                }
            }
        }
        assert!(leaked.is_empty(), "test-only references survived: {leaked:?}");
        assert!(invalid.is_empty(), "stripped syntax is invalid: {invalid:?}");
    }

    #[test]
    fn a_brace_inside_a_literal_does_not_open_a_block() {
        let src = "fn live() { crate::a::b(); }\n\
                   #[cfg(test)]\nmod tests { let s = \"}}}\"; let c = '{'; }\n\
                   fn also_live() { crate::c::d(); }\n";
        let stripped = strip_test_blocks(src);
        assert!(stripped.contains("crate::a::b"));
        assert!(
            stripped.contains("crate::c::d"),
            "the block must close despite the braces in the literals"
        );
        assert!(!stripped.contains("let s ="), "the test block must be gone");
    }

    #[test]
    fn an_unclosed_test_block_drops_the_remainder_rather_than_keeping_it() {
        let src = "fn live() { crate::a::b(); }\n#[cfg(test)]\nmod tests { oops\n";
        let stripped = strip_test_blocks(src);
        assert!(stripped.contains("crate::a::b"));
        assert!(!stripped.contains("oops"));
    }

    #[test]
    fn a_module_named_in_a_comment_is_not_a_reference() {
        let src = "//! See [`crate::dead::module`] for why.\n\
                   /// Also crate::other::dead.\n\
                   fn live() { crate::real::thing(); }\n\
                   /* crate::block::comment */\n";
        let stripped = strip_comments(src);
        assert!(stripped.contains("crate::real::thing"));
        assert!(!stripped.contains("crate::dead::module"));
        assert!(!stripped.contains("crate::other::dead"));
        assert!(!stripped.contains("crate::block::comment"));
    }

    #[test]
    fn a_string_literal_is_not_a_reference() {
        let src = "let msg = \"see crate::dead::module\"; crate::real::thing();\n";
        let stripped = strip_comments(src);
        assert!(stripped.contains("crate::real::thing"), "{stripped}");
        assert!(!stripped.contains("crate::dead::module"), "{stripped}");
    }

    #[test]
    fn a_double_slash_inside_a_string_does_not_start_a_comment() {
        let src = "let url = \"https://example.com\"; crate::real::thing();\n";
        assert!(strip_comments(src).contains("crate::real::thing"));
    }

    #[test]
    fn a_raw_string_is_skipped_whole() {
        let src = "let q = r#\"crate::dead::module\"#; crate::real::thing();\n";
        let stripped = strip_comments(src);
        assert!(stripped.contains("crate::real::thing"), "{stripped}");
        assert!(!stripped.contains("crate::dead::module"), "{stripped}");
    }

    #[test]
    fn a_quote_mark_inside_a_character_literal_does_not_open_a_string() {
        let src = "let t = s.trim_matches(['\"', '\\'']); crate::real::thing();\n";
        let stripped = strip_comments(src);
        assert!(stripped.contains("crate::real::thing"), "{stripped}");
    }

    #[test]
    fn a_lifetime_is_not_a_character_literal() {
        let src = "fn f<'a>(x: &'a str) -> &'static str { crate::real::thing(x) }\n";
        let stripped = strip_comments(src);
        assert!(stripped.contains("crate::real::thing"), "{stripped}");
        assert!(stripped.contains("'static"), "{stripped}");
    }

    #[test]
    fn an_escaped_quote_mark_is_measured_past_rather_than_opening_a_string() {
        let src = "let c = '\\\"'; crate::real::thing();\n";
        let stripped = strip_comments(src);
        assert!(stripped.contains("crate::real::thing"), "{stripped}");
    }

    #[test]
    fn every_escape_form_measures_to_its_own_closing_quote() {
        for (src, want) in [
            ("'a'", 3),
            ("'\\n'", 4),
            ("'\\\\'", 4),
            ("'\\''", 4),
            ("'\u{2014}'", 5),
            ("'\\u{1F600}'", 11),
        ] {
            assert_eq!(char_literal_end(src, 0), Some(want), "{src}");
        }
        assert_eq!(char_literal_end("'static", 0), None);
        assert_eq!(char_literal_end("'a>", 0), None);
    }

    #[test]
    fn braced_use_trees_are_flattened() {
        let flat = flatten_use_trees("use crate::modes::{gates, package};\n");
        assert!(flat.contains("crate::modes::gates"));
        assert!(flat.contains("crate::modes::package"));
    }

    #[test]
    fn the_graph_builds_in_one_pass_and_stays_fast() {
        let started = std::time::Instant::now();
        let graph = reference_graph();
        let took = started.elapsed();
        assert!(!graph.is_empty());
        assert!(
            took < std::time::Duration::from_secs(20),
            "building the reference graph took {took:?} - it is meant to be one \
             linear pass, cached; a per-pair scan is quadratic and looks like a hang"
        );
    }
}
