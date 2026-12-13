#[path = "common/reads.rs"]
mod reads;

use std::path::{Path, PathBuf};

struct Block {
    line: usize,
    text: String,
}

fn blocks(source: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    let mut start = 0usize;
    let mut inside_literal = false;
    for (index, line) in source.lines().enumerate() {
        let trimmed = line.trim_start();
        if inside_literal {
            if literal_closes(line) {
                inside_literal = false;
            }
            if !current.is_empty() {
                out.push(Block {
                    line: start,
                    text: current.join("\n"),
                });
                current.clear();
            }
            continue;
        }
        if !trimmed.starts_with("//") && literal_opens(line) {
            inside_literal = true;
            if !current.is_empty() {
                out.push(Block {
                    line: start,
                    text: current.join("\n"),
                });
                current.clear();
            }
            continue;
        }
        if trimmed.starts_with("//") {
            if current.is_empty() {
                start = index + 1;
            }
            current.push(trimmed);
        } else if !current.is_empty() {
            out.push(Block {
                line: start,
                text: current.join("\n"),
            });
            current.clear();
        }
    }
    if !current.is_empty() {
        out.push(Block {
            line: start,
            text: current.join("\n"),
        });
    }
    out
}

fn literal_opens(line: &str) -> bool {
    if line.contains("r#\"") && !line.contains("\"#") {
        return true;
    }
    line.trim_end().ends_with('\\') && unescaped_quotes(line) % 2 == 1
}

fn literal_closes(line: &str) -> bool {
    line.contains("\"#") || unescaped_quotes(line) % 2 == 1
}

fn unescaped_quotes(line: &str) -> usize {
    let bytes: Vec<char> = line.chars().collect();
    let mut count = 0;
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            '\\' => index += 1,
            '\'' if index + 2 < bytes.len()
                && bytes[index + 1] == '"'
                && bytes[index + 2] == '\'' =>
            {
                index += 2;
            }
            '"' => count += 1,
            _ => {}
        }
        index += 1;
    }
    count
}

fn balanced(text: &str) -> bool {
    if !text.replace("\\\"", "").matches('"').count().is_multiple_of(2) {
        return false;
    }
    text.matches('\u{201C}').count() == text.matches('\u{201D}').count()
}

fn unbalanced(files: &[PathBuf]) -> Vec<String> {
    let mut out = Vec::new();
    for path in files {
        let source = reads::must_read(path);
        for block in blocks(&source) {
            if !balanced(&block.text) {
                let opening = block.text.lines().next().unwrap_or_default();
                out.push(format!(
                    "  {}:{}  {}",
                    path.display(),
                    block.line,
                    opening.chars().take(90).collect::<String>()
                ));
            }
        }
    }
    out
}

const NOT_THIS_REPOSITORY: &[&str] = &[
    ".git",
    "target",
    "dist",
    "work",
    "node_modules",
    "__pycache__",
    ".venv",
];

fn belongs_to_the_repository(path: &Path) -> bool {
    !path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| NOT_THIS_REPOSITORY.contains(&name))
}

fn named(directory: &Path, extension: &str, into: &mut Vec<PathBuf>) {
    for entry in reads::absent_or_list(directory) {
        let path = entry.path();
        if !belongs_to_the_repository(&path) {
            continue;
        }
        if path.is_dir() {
            named(&path, extension, into);
        } else if path.extension().is_some_and(|found| found == extension) {
            into.push(path);
        }
    }
}

fn sources(directory: &Path, into: &mut Vec<PathBuf>) {
    named(directory, "rs", into)
}

fn markdown(directory: &Path, into: &mut Vec<PathBuf>) {
    named(directory, "md", into)
}

fn paragraphs(source: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    let mut start = 0usize;
    let mut fenced = false;
    for (index, line) in source.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        if trimmed.is_empty() {
            if !current.is_empty() {
                out.push(Block {
                    line: start + 1,
                    text: current.join("\n"),
                });
                current.clear();
            }
            continue;
        }
        if current.is_empty() {
            start = index;
        }
        current.push(line);
    }
    if !current.is_empty() {
        out.push(Block {
            line: start + 1,
            text: current.join("\n"),
        });
    }
    out
}

fn unbalanced_prose(files: &[PathBuf]) -> Vec<String> {
    let mut out = Vec::new();
    for path in files {
        let source = reads::must_read(path);
        for block in paragraphs(&source) {
            if !balanced(&block.text) {
                let opening = block.text.lines().next().unwrap_or_default();
                out.push(format!(
                    "  {}:{}  {}",
                    path.display(),
                    block.line,
                    opening.chars().take(90).collect::<String>()
                ));
            }
        }
    }
    out
}

#[test]
fn no_comment_holds_half_a_quotation() {
    let crate_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for directory in ["src", "tests"] {
        let root = crate_root.join(directory);
        let before = files.len();
        sources(&root, &mut files);
        assert!(
            files.len() > before + 20,
            "the walk found {} file(s) under {}, which is not a directory of \
             this crate — a scan that reads nothing passes for the wrong reason",
            files.len() - before,
            root.display()
        );
    }
    assert!(
        files.len() > 400,
        "the walk found {} files across src/ and tests/, which is not this \
         crate — losing a directory must fail here, not narrow the claim",
        files.len()
    );

    let faults = unbalanced(&files);
    assert!(
        faults.is_empty(),
        "{} comment block(s) open a quotation and never close it, or close one \
         that was never opened:\n{}\n\nRewrite the passage as plain prose. The \
         reasoning is what the comment is for; whose words they were is not.",
        faults.len(),
        faults.join("\n")
    );
}

#[test]
fn no_shipped_prose_holds_half_a_quotation() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("the crate lives at <repo>/crates/resolute");
    let mut files = Vec::new();
    markdown(repo_root, &mut files);
    assert!(
        files.len() > 15,
        "the walk found {} markdown file(s) in this repository, which cannot be \
         right — a scan that reads nothing passes for the wrong reason",
        files.len()
    );

    let faults = unbalanced_prose(&files);
    assert!(
        faults.is_empty(),
        "{} paragraph(s) of shipped prose open a quotation and never close it, \
         or close one that was never opened:\n{}\n\nA stranger reads these \
         first.",
        faults.len(),
        faults.join("\n")
    );
}

#[test]
fn a_planted_half_quotation_in_prose_is_found_and_a_whole_one_is_not() {
    let dir = resolute::storage::scratch::root().join(format!(
        "resolute-prosegate-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let broken = dir.join("broken.md");
    std::fs::write(
        &broken,
        "# A document\n\nA paragraph that opens a quotation, \"like this, and \
         never closes it.\n\nA separate paragraph.\n",
    )
    .unwrap();

    let curly = dir.join("curly.md");
    std::fs::write(
        &curly,
        "# A document\n\nA paragraph with \u{201C}an opener and no closer.\n",
    )
    .unwrap();

    let whole = dir.join("whole.md");
    std::fs::write(
        &whole,
        "# A document\n\nA \"whole quotation\" and \u{201C}a typographic one.\u{201D}\n\n\
         ```sh\nsay \"one\n```\n",
    )
    .unwrap();

    let found = unbalanced_prose(&[broken.clone(), curly.clone(), whole.clone()]);
    std::fs::remove_dir_all(&dir).ok();
    assert_eq!(
        found.len(),
        2,
        "the prose scan did not separate the two broken paragraphs from the \
         whole one and the fenced example: {found:?}"
    );
    assert!(
        found.iter().any(|f| f.contains("broken.md")),
        "the straight-quote fault was not reported: {found:?}"
    );
    assert!(
        found.iter().any(|f| f.contains("curly.md")),
        "the typographic fault was not reported, so that half of the check is \
         dead: {found:?}"
    );
}

#[test]
fn a_planted_half_quotation_is_found_and_a_whole_one_is_not() {
    let dir = resolute::storage::scratch::root().join(format!(
        "resolute-quotegate-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let broken = dir.join("broken.rs");
    std::fs::write(
        &broken,
        "//! A module.\n//!\n//! \"An opening quote with no close.\nfn nothing() {}\n",
    )
    .unwrap();

    let whole = dir.join("whole.rs");
    std::fs::write(
        &whole,
        "//! A module.\n//!\n//! \"A quotation that closes.\"\n\
         //! And an escaped one: U+201C is `\\\"`.\nfn nothing() {}\n",
    )
    .unwrap();

    let found = unbalanced(&[broken.clone(), whole.clone()]);
    assert_eq!(
        found.len(),
        1,
        "the scan did not separate a half quotation from a whole one: {found:?}"
    );
    assert!(
        found[0].contains("broken.rs"),
        "the wrong file was reported: {found:?}"
    );

    let split = dir.join("split.rs");
    std::fs::write(
        &split,
        "// \"opens here\nfn a() {}\n// closes here\"\nfn b() {}\n",
    )
    .unwrap();
    assert_eq!(
        unbalanced(&[split]).len(),
        2,
        "two comment blocks sharing one quotation read as balanced, so the \
         unit is not the block"
    );

    let fixture = dir.join("fixture.rs");
    std::fs::write(
        &fixture,
        "fn plants() {\n    let source = \"\\\n// \\\"an opening quote with no close\n\";\n}\n",
    )
    .unwrap();
    assert!(
        unbalanced(&[fixture]).is_empty(),
        "a half quotation inside a string fixture was read as this crate's own"
    );

    let after = dir.join("after.rs");
    std::fs::write(
        &after,
        "fn plants() {\n    let source = \"nothing\";\n}\n// \"and now a real half quotation\n",
    )
    .unwrap();
    assert_eq!(
        unbalanced(&[after]).len(),
        1,
        "the string-literal skip did not end where the literal did"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
