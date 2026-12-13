#[path = "common/shipping.rs"]
mod shipping;

#[path = "common/reads.rs"]
mod reads;

use std::path::PathBuf;

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("the crate lives at <repository>/crates/resolute")
        .to_path_buf()
}

fn published(suffixes: &[&str]) -> Vec<String> {
    shipping::paths_ending_in(suffixes)
}

const THIS_GATE: &str = "crates/resolute/tests/comment_surface_gate.rs";

pub fn comment_runs(source: &str) -> Vec<(usize, String)> {
    let bytes = source.as_bytes();
    let code = code_without_literals_or_comments(source);
    let mut out: Vec<(usize, String)> = Vec::new();
    let mut i = 0usize;
    let mut line = 1usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                line += 1;
                i += 1;
            }
            b'r' if raw_string_hashes(bytes, i).is_some() => {
                let hashes = raw_string_hashes(bytes, i).expect("just measured");
                i += 1 + hashes + 1;
                let close: Vec<u8> = std::iter::once(b'"')
                    .chain(std::iter::repeat_n(b'#', hashes))
                    .collect();
                let end = find_from(bytes, i, &close).unwrap_or(bytes.len());
                line += source[i..end.min(source.len())].matches('\n').count();
                i = (end + close.len()).min(bytes.len());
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
                    if i < bytes.len() && bytes[i] == b'\n' {
                        line += 1;
                    }
                    i += 1;
                }
                i += 1;
            }
            b'#' if doc_attribute_end(&code, i).is_some() => {
                let end = doc_attribute_end(&code, i).expect("just measured");
                out.push((line, source[i..end].trim().to_string()));
                line += source[i..end].matches('\n').count();
                i = end;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                let start = i;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                out.push((line, source[start..i].trim().to_string()));
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let start = i;
                let opened = line;
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    if bytes[i] == b'\n' {
                        line += 1;
                    }
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                out.push((opened, source[start..i].trim().to_string()));
            }
            _ => i += 1,
        }
    }
    out
}

fn raw_string_hashes(bytes: &[u8], at: usize) -> Option<usize> {
    if bytes.get(at) != Some(&b'r') {
        return None;
    }
    let mut hashes = 0usize;
    let mut i = at + 1;
    while bytes.get(i) == Some(&b'#') {
        hashes += 1;
        i += 1;
    }
    if bytes.get(i) == Some(&b'"') {
        Some(hashes)
    } else {
        None
    }
}

fn char_literal_ends(bytes: &[u8], at: usize) -> Option<usize> {
    if bytes.get(at) != Some(&b'\'') {
        return None;
    }
    let mut i = at + 1;
    if bytes.get(i) == Some(&b'\\') {
        i += 1;
    }
    i += 1;
    if bytes.get(i) == Some(&b'\'') {
        Some(i + 1)
    } else {
        None
    }
}

fn find_from(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || from >= bytes.len() {
        return None;
    }
    (from..=bytes.len().saturating_sub(needle.len()))
        .find(|&at| &bytes[at..at + needle.len()] == needle)
}

fn code_without_literals_or_comments(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut code = bytes.to_vec();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        if let Some(hashes) = raw_string_hashes(bytes, i) {
            let from = i + hashes + 2;
            let close: Vec<u8> = std::iter::once(b'"').chain(std::iter::repeat_n(b'#', hashes)).collect();
            i = find_from(bytes, from, &close).map_or(bytes.len(), |end| end + close.len());
        } else if let Some(end) = char_literal_ends(bytes, i) {
            i = end;
        } else if bytes[i] == b'"' {
            i += 1;
            while i < bytes.len() {
                match bytes[i] {
                    b'\\' => i = (i + 2).min(bytes.len()),
                    b'"' => { i += 1; break; }
                    _ => i += 1,
                }
            }
        } else if bytes[i..].starts_with(b"//") {
            while i < bytes.len() && bytes[i] != b'\n' { i += 1; }
        } else if bytes[i..].starts_with(b"/*") {
            let mut depth = 1;
            i += 2;
            while i < bytes.len() && depth > 0 {
                if bytes[i..].starts_with(b"/*") { depth += 1; i += 2; }
                else if bytes[i..].starts_with(b"*/") { depth -= 1; i += 2; }
                else { i += 1; }
            }
        } else {
            i += 1;
            continue;
        }
        for byte in &mut code[start..i] {
            if *byte != b'\n' { *byte = b' '; }
        }
    }
    String::from_utf8(code).expect("masking complete literals and comments preserves UTF-8")
}

fn documentation_attribute(body: &str) -> bool {
    let body = body.trim();
    let name_end = body.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(body.len());
    let (name, rest) = body.split_at(name_end);
    let rest = rest.trim();
    if name == "doc" { return rest.starts_with('='); }
    if name != "cfg_attr" { return false; }
    let Some(arguments) = rest.strip_prefix('(').and_then(|held| held.strip_suffix(')')) else { return false; };
    let mut depth = 0usize;
    let mut start = 0;
    let mut first = true;
    for (at, character) in arguments.char_indices().chain(std::iter::once((arguments.len(), ','))) {
        match character {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                if !first && documentation_attribute(&arguments[start..at]) { return true; }
                first = false;
                start = at + 1;
            }
            _ => {}
        }
    }
    false
}

fn doc_attribute_end(code: &str, at: usize) -> Option<usize> {
    let bytes = code.as_bytes();
    let mut i = at + 1;
    if bytes.get(i) == Some(&b'!') { i += 1; }
    while bytes.get(i).is_some_and(u8::is_ascii_whitespace) { i += 1; }
    if bytes.get(i) != Some(&b'[') { return None; }
    let start = i + 1;
    let mut depth = 1;
    i += 1;
    while i < bytes.len() && depth > 0 {
        match bytes[i] { b'[' => depth += 1, b']' => depth -= 1, _ => {} }
        i += 1;
    }
    let end = if depth == 0 { i - 1 } else { i };
    documentation_attribute(&code[start..end]).then_some(i)
}

pub fn excused(run: &str, following: &str) -> bool {
    let Some(first) = run.lines().next().map(str::trim_start) else { return false; };
    if let Some(identifier) = first.strip_prefix("// SPDX-License-Identifier:") {
        return run.lines().count() == 1 && !identifier.trim().is_empty();
    }
    if !first.starts_with("// SAFETY:") || !run.lines().all(|line| {
        let line = line.trim_start();
        line.starts_with("//") && !line.starts_with("///") && !line.starts_with("//!")
    }) { return false; }
    static UNSAFE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"\bunsafe\s*(?:\{|fn\b|impl\b|trait\b|extern\b)").expect("unsafe block or item spelling"));
    let code = code_without_literals_or_comments(following);
    UNSAFE.find_iter(&code).any(|found| !code[..found.start()].ends_with("r#"))
}

pub fn hash_comment(line: &str) -> bool {
    let held = line.trim_start();
    held.starts_with('#') && !held.starts_with("#!")
}

fn joined_runs(source: &str) -> Vec<(usize, String)> {
    let runs = comment_runs(source);
    let mut out: Vec<(usize, String)> = Vec::new();
    for (line, text) in runs {
        match out.last_mut() {
            Some((first, held)) if line == *first + held.lines().count()
                && !held.trim_start().starts_with("// SPDX-License-Identifier:")
                && !text.trim_start().starts_with("// SPDX-License-Identifier:") => {
                held.push('\n');
                held.push_str(&text);
            }
            _ => out.push((line, text)),
        }
    }
    out
}

fn unexcused_comments(source: &str) -> Vec<(usize, String)> {
    let lines: Vec<&str> = source.lines().collect();
    joined_runs(source).into_iter().filter(|(line, run)| {
        let start = line - 1;
        let as_written = run.lines().enumerate().all(|(offset, comment)| {
            lines.get(start + offset).is_some_and(|actual| actual.trim_start().starts_with(comment.trim_start()))
        });
        let following = lines.get(start + run.lines().count()).copied().unwrap_or("");
        !as_written || !excused(run, following)
    }).collect()
}

#[test]
fn control_the_rust_comment_exception_does_not_follow_an_incidental_safety_word() {
    let planted = "// see SAFETY: notes\nfn ordinary() {}\n";
    assert_eq!(unexcused_comments(planted).len(), 1, "an incidental SAFETY word excused an ordinary comment");
}

#[test]
fn control_the_rust_comment_exception_ends_at_a_nonunsafe_line() {
    let planted = format!("// SAFETY: a pointer contract\n{}fn ordinary() {{}}\n", "// further text\n".repeat(40));
    assert_eq!(unexcused_comments(&planted).len(), 1, "a long SAFETY-led run above ordinary code was excused");
}

#[test]
fn control_the_rust_comment_exception_sees_doc_attributes() {
    for planted in ["#[doc = \"text\"]\nfn ordinary() {}\n", "#[cfg_attr(any(), doc = \"text\")]\nfn ordinary() {}\n", "#[doc\n= r#\"text ]\"#]\nfn ordinary() {}\n"] {
        assert_eq!(unexcused_comments(planted).len(), 1, "an attribute comment was missed: {planted}");
    }
}

#[test]
fn control_the_rust_comment_exception_does_not_extend_a_license_line() {
    for planted in ["// see SPDX notes\nfn ordinary() {}\n", "// SPDX-License-Identifier: AGPL-3.0-only\n// an ordinary note\nfn ordinary() {}\n"] {
        assert!(!unexcused_comments(planted).is_empty(), "a license word excused unrelated text: {planted}");
    }
}

#[test]
fn control_the_rust_comment_exception_does_not_read_unsafe_out_of_a_literal() {
    let planted = "// SAFETY: a pointer contract\nlet text = \"unsafe {\";\n";
    assert_eq!(unexcused_comments(planted).len(), 1, "unsafe in a string excused a comment above ordinary code");
}

#[test]
fn control_the_rust_comment_keyword_cannot_be_a_raw_identifier() {
    let planted = "// SAFETY: a pointer contract\nlet value = r#unsafe { field: 1 };\n";
    assert_eq!(unexcused_comments(planted).len(), 1, "a raw identifier excused a note above a safe struct literal");
}

#[test]
fn control_the_rust_comment_keyword_doc_must_be_an_attribute_not_a_condition() {
    let source = "#[cfg_attr(doc = \"selected\", allow(dead_code))]\nfn ordinary() {}\n";
    assert!(unexcused_comments(source).is_empty(), "a cfg condition was mistaken for a documentation attribute");
}

#[test]
fn control_the_rust_comment_run_cannot_cross_a_line_of_code() {
    let planted = concat!("// SAFETY: a pointer contract\n", "ordinary(); // a trailing note\n", "unsafe {}\n");
    assert_eq!(unexcused_comments(planted).len(), 1, "a SAFETY run swallowed a line of ordinary code before the unsafe block");
}

#[test]
fn no_rust_file_the_repository_publishes_carries_a_comment_it_is_not_excused() {
    let files = published(&[".rs"]);
    assert!(
        files.len() > 400,
        "only {} Rust file(s) are tracked, so this walk reads almost nothing",
        files.len()
    );

    let root = repository();
    let mut kept = Vec::new();
    let mut read = 0usize;
    for named in &files {
        if named == THIS_GATE {
            continue;
        }
        let source = reads::must_read(&root.join(named));
        read += 1;
        for (line, run) in unexcused_comments(&source) {
            kept.push(format!(
                "{named}:{line}  {}",
                run.lines().next().unwrap_or("")
            ));
        }
    }
    assert!(read > 400, "only {read} file(s) were opened");
    assert!(
        kept.is_empty(),
        "\n\nThis tree carries no comments. A license identifier and a note above \
         an unsafe block are the two that stay:\n\n  {}\n",
        kept.join("\n  ")
    );
}

#[test]
fn no_script_the_repository_publishes_carries_a_comment_below_its_first_line() {
    let files = published(&[".sh", ".py"]);
    assert!(
        files.len() >= 8,
        "only {} script(s) are tracked, so this walk reads almost nothing",
        files.len()
    );

    let root = repository();
    let mut kept = Vec::new();
    for named in &files {
        let source = reads::must_read(&root.join(named));
        for (number, line) in source.lines().enumerate() {
            if hash_comment(line) {
                kept.push(format!("{named}:{}  {}", number + 1, line.trim()));
            }
        }
    }
    assert!(
        kept.is_empty(),
        "\n\nA script publishes the same way the source does, and the only hash \
         line it carries is one naming an interpreter - its own, or that of a \
         script it writes:\n\n  {}\n",
        kept.join("\n  ")
    );
}

#[test]
fn control_a_planted_comment_is_reported_and_one_inside_a_string_is_not() {
    let planted = concat!("fn a() {}\n", "// what this is really for\n", "fn b() {}\n");
    let found = comment_runs(planted);
    assert_eq!(
        found.len(),
        1,
        "a comment on its own line went unreported: {found:?}"
    );
    assert_eq!(found[0].0, 2, "the line reported is not the line it is on");
    assert!(!excused(&found[0].1, "fn ordinary() {}"));

    let blocked = concat!(
        "fn a() {}\n",
        "/* what this is\n   really for */\n",
        "fn b() {}\n"
    );
    assert_eq!(
        comment_runs(blocked).len(),
        1,
        "a block comment went unreported"
    );

    for held in [
        "const S: &str = \"// not a comment\";\n",
        "const S: &str = \"/* not a comment */\";\n",
        concat!("const S: &str = r#\"a \" b ", "// not a comment\"#;\n"),
        "const C: char = '/';\nconst D: char = '/';\n",
        r##"const S: &str = r#"#[doc = "not a comment"]"#;"##,
    ] {
        assert!(
            comment_runs(held).is_empty(),
            "comment-shaped text inside a literal was reported, so the walk invents \
             findings: {held}"
        );
    }

    let quoting_char = concat!(
        "const C: char = '\"';\n",
        "// what this is really for\n",
        "fn a() {}\n"
    );
    let found = comment_runs(quoting_char);
    assert_eq!(
        found.len(),
        1,
        "a character literal holding a quote opened a string that swallowed the \
         comment after it: {found:?}"
    );
    assert_eq!(found[0].0, 2);

    let spanning = concat!(
        "fn a() {}\n",
        "/* one\n   two\n   three */\n",
        "fn b() {}\n"
    );
    let block = comment_runs(spanning);
    assert_eq!(block.len(), 1);
    assert_eq!(
        block[0].0, 2,
        "a block comment is reported at the line it ends on rather than the line it \
         opens on, so a run beside it joins the wrong neighbor"
    );

    let above = concat!(
        "// what this is really for\n",
        "// SAFETY: the pointer is valid for the call.\n"
    );
    let joined = joined_runs(above);
    assert_eq!(joined.len(), 1, "the two lines did not read as one run");
    assert!(
        !excused(&joined[0].1, "unsafe {}"),
        "an ordinary comment sitting above an excused note is excused with it"
    );

    let script = concat!(
        "#!/bin/sh\n",
        "set -e\n",
        "cat > postinst <<'EOF'\n",
        "#!/bin/sh\n",
        "EOF\n",
        "# what this is really for\n"
    );
    let hashed: Vec<usize> = script
        .lines()
        .enumerate()
        .filter(|(_, line)| hash_comment(line))
        .map(|(number, _)| number + 1)
        .collect();
    assert_eq!(
        hashed,
        vec![6],
        "the script walk reads an interpreter line as a comment, or misses one that \
         is a comment"
    );

    for excusable in [
        "// SPDX-License-Identifier: AGPL-3.0-only\n",
        "        // SAFETY: the pointer is valid for the call.\nunsafe {}\n",
        "// SAFETY: the pointer is valid.\n// It stays owned throughout the call.\nlet x = unsafe { call() };\n",
        "// SAFETY: the caller owns the descriptor.\npub unsafe fn call(\n    fd: i32,\n) {}\n",
        "// SAFETY: the contract is held.\nunsafe impl Send for Owned {}\n",
        "// SAFETY: the contract is held.\nunsafe trait Contract {}\n",
        "// SAFETY: the ABI is held.\nunsafe extern \"C\" { fn call(); }\n",
        "// SPDX-License-Identifier: AGPL-3.0-only\n// SAFETY: the pointer is valid.\nunsafe {}\n",
    ] {
        assert!(!comment_runs(excusable).is_empty(), "nothing was read out of {excusable:?}");
        assert!(unexcused_comments(excusable).is_empty(), "an excused note was reported: {excusable}");
    }
    let doc = "/// # Safety\n/// The caller owns the descriptor.\npub unsafe fn call() {}\n";
    assert_eq!(unexcused_comments(doc).len(), 1, "a doc safety section was excused instead of a plain SAFETY note");

}

fn page_comments(arguments: &[String]) -> Vec<String> {
    let output = std::process::Command::new("node")
        .arg("dashboard/tests/comment-surface.cjs").args(arguments)
        .current_dir(repository()).output().expect("node starts the page comment parser");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).expect("the page comment parser returns its findings")
}

fn line_comment_in_page_source(line: &str) -> bool {
    !page_comments(&["--text".into(), line.into()]).is_empty()
}

#[test]
fn no_page_source_carries_a_comment() {
    let files: Vec<String> = published(&[".ts", ".tsx"])
        .into_iter().filter(|path| path.starts_with("dashboard/src/")).collect();
    assert!(files.len() >= 20, "only {} page source file(s) are tracked, so this walk reads almost nothing", files.len());
    let kept = page_comments(&files);
    assert!(kept.is_empty(), "The page source publishes no comments: {}", kept.join("\n"));
}

#[test]
fn the_page_comment_reading_sees_each_form() {
    for commented in ["// a note", "  /* a note */", "    {/* a note */}", "const x = 1 // a note", "const x = /* a note */ 1", "const x = <div>{/* a note */}</div>"] {
        assert!(line_comment_in_page_source(commented), "{commented}");
    }
    for code in ["const url = 'https://example.invalid/x'", "let half = a / b;", "<div />", "const regex = /https?:\\/\\//", "const text = `// plain text`", "const view = <div>// plain text</div>"] {
        assert!(!line_comment_in_page_source(code), "{code}");
    }
}

#[test]
fn a_rename_from_a_wide_name_is_read_as_its_new_path() {
    let arriving = shipping::arriving_in("R  crates/document.md\0éé.md\0?? crates/new.rs\0");
    assert_eq!(arriving, vec!["crates/document.md".to_string(), "crates/new.rs".to_string()]);
}
