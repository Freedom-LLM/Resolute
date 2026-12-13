#[path = "common/source.rs"]
mod source;

#[path = "common/reads.rs"]
mod reads;

use source::strip_test_blocks;

#[test]
fn a_test_block_goes_and_the_shipping_code_after_it_stays() {
    let src =
        "fn before() {}\n\n#[cfg(test)]\nmod tests {\n    fn inside() {}\n}\n\nfn after() {}\n";
    let held = strip_test_blocks(src);
    assert!(held.contains("fn before()"), "{held}");
    assert!(
        held.contains("fn after()"),
        "the code below a test block was discarded:\n{held}"
    );
    assert!(
        !held.contains("fn inside()"),
        "a test function survived:\n{held}"
    );
}

#[test]
fn a_raw_string_holding_a_brace_does_not_end_the_block_early() {
    let src = "#[cfg(test)]\nmod tests {\n    const T: &str = r#\"a { brace\"#;\n    fn inside() {}\n}\n\nfn after() {}\n";
    let held = strip_test_blocks(src);
    assert!(
        !held.contains("fn inside()"),
        "a brace inside a raw string closed the test block early, so test code reads \
         as shipping code:\n{held}"
    );
    assert!(held.contains("fn after()"), "{held}");
}

#[test]
fn a_char_literal_holding_a_brace_or_a_quote_does_not_desync_the_walk() {
    for literal in ["'{'", "'}'", "'\"'"] {
        let src = format!(
            "#[cfg(test)]\nmod tests {{\n    fn inside() {{ let _ = {literal}; }}\n}}\n\nfn after() {{}}\n"
        );
        let held = strip_test_blocks(&src);
        assert!(
            !held.contains("fn inside()"),
            "the char literal {literal} desynced the walk, so test code reads as \
             shipping code:\n{held}"
        );
        assert!(
            held.contains("fn after()"),
            "the char literal {literal} swallowed the rest of the file:\n{held}"
        );
    }
}

#[test]
fn a_gated_declaration_with_no_block_takes_only_its_own_line() {
    let src = "fn before() {}\n#[cfg(test)]\nmod helper;\nfn after() {}\n";
    let held = strip_test_blocks(src);
    assert_eq!(
        held.matches("fn before()").count(),
        1,
        "the file prefix was emitted twice, so every walker counts what is there once \
         as though it were there twice:\n{held}"
    );
    assert!(held.contains("fn after()"), "{held}");
    assert!(
        !held.contains("mod helper;"),
        "the gated declaration stayed:\n{held}"
    );
}

#[test]
fn a_stray_closing_brace_is_answered_rather_than_panicked_on() {
    let src = "#[cfg(test)]\nmod tests {\n    const S: &str = \"}\";\n}\nfn after() {}\n";
    let held = strip_test_blocks(src);
    assert!(held.contains("fn after()"), "{held}");
}

#[test]
fn no_test_function_survives_the_strip_anywhere_in_the_crate() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    walk(&root, &mut files);
    assert!(
        files.len() > 100,
        "the walk read {} files, so it is reading nothing",
        files.len()
    );
    let mut leaking = Vec::new();
    let mut truncated = Vec::new();
    for path in &files {
        let text = reads::must_read(path);
        let held = strip_test_blocks(&text);
        let named = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .to_string_lossy()
            .to_string();
        if held.contains("#[test]") {
            leaking.push(named.clone());
        }
        if held.lines().count() != text.lines().count() {
            truncated.push(named);
        }
    }
    assert!(
        leaking.is_empty(),
        "test code survives the strip in these files, so every walker that calls it \
         reads test code as shipping code: {leaking:?}"
    );
    assert!(
        truncated.is_empty(),
        "the strip changed how many lines these files have, so a walker that reports \
         a line number after stripping points at the wrong line of the real file: \
         {truncated:?}"
    );
}

fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, out);
        } else if path.extension().is_some_and(|held| held == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn the_words_inside_a_string_or_a_comment_are_not_an_attribute() {
    let src = concat!(
        "fn before() {}\n",
        "const NEEDLE: &str = \"#[cfg(",
        "test)]\";\n",
        "/// A doc comment naming #[cfg(",
        "test)] in prose.\n",
        "fn after() {}\n"
    );
    let held = strip_test_blocks(src);
    assert_eq!(
        held, src,
        "a file with no test block came back changed, so the strip fires on the words \
         wherever they appear and blanks shipping code that only mentions them"
    );
}

#[test]
fn a_real_attribute_below_a_mention_is_still_removed() {
    let src = concat!(
        "const NEEDLE: &str = \"#[cfg(",
        "test)]\";\n",
        "#[cfg(",
        "test)]\nmod tests {\n    fn inside() {}\n}\n",
        "fn after() {}\n"
    );
    let held = strip_test_blocks(src);
    assert!(
        held.contains("const NEEDLE"),
        "the mention was taken for an attribute:\n{held}"
    );
    assert!(
        !held.contains("fn inside()"),
        "the real block survived:\n{held}"
    );
    assert!(held.contains("fn after()"), "{held}");
}

#[test]
fn a_line_keeps_its_number_through_the_strip() {
    let src =
        "fn before() {}\n\n#[cfg(test)]\nmod tests {\n    fn inside() {}\n}\n\nfn after() {}\n";
    let held = strip_test_blocks(src);
    assert_eq!(
        held.lines().count(),
        src.lines().count(),
        "the strip changed the line count, so a walker that reports the number of a \
         line it found points at a different line of the file it names"
    );
    let at = held
        .lines()
        .position(|line| line.contains("fn after()"))
        .expect("the line after the block");
    let was = src
        .lines()
        .position(|line| line.contains("fn after()"))
        .expect("the same line in the original");
    assert_eq!(at, was, "the line moved: {held:?}");
}

fn cutting_needles() -> [&'static str; 3] {
    [
        concat!("\"\\n#[cfg(", "test)]\\nmod \""),
        concat!("\"\\n#[cfg(", "test)]\\n\""),
        module_name_needle(),
    ]
}

fn module_name_needle() -> &'static str {
    static NEEDLE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NEEDLE
        .get_or_init(|| format!("\"mod {}\"", "tests"))
        .as_str()
}

#[test]
fn nothing_isolates_shipping_code_by_cutting_at_the_first_test_module() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    walk(&root.join("src"), &mut files);
    walk(&root.join("tests"), &mut files);
    assert!(
        files.len() > 200,
        "the walk read {} file(s), so it is reading nothing",
        files.len()
    );
    let needles = cutting_needles();
    let mut cutting = Vec::new();
    for path in &files {
        let named = path
            .strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .to_string();
        if named.ends_with("product_source_scan_gate.rs") {
            continue;
        }
        let text = reads::must_read(path);
        for (number, line) in text.lines().enumerate() {
            if needles.iter().any(|needle| line.contains(needle)) {
                cutting.push(format!("{named}:{}", number + 1));
            }
        }
    }
    assert!(
        cutting.is_empty(),
        "\n\nThese cut a file at its first test module to reach its shipping code. A \
         file with a second test block, or with the attribute on an item above the \
         module, loses every line below the cut - and a walker reading a file that \
         short sees nothing and reports it clean:\n\n  {}\n\n\
         Use the shared stripper, which removes each block by matching braces.\n",
        cutting.join("\n  ")
    );
}

#[test]
fn control_the_cut_scan_reports_a_cut_at_the_module_name_and_leaves_the_stripper_alone() {
    let needles = cutting_needles();
    let matches = |line: &str| needles.iter().any(|needle| line.contains(needle));

    for cutting in [
        concat!(
            "    let live = source.split(\"mod ",
            "tests\").next().unwrap_or_default();"
        ),
        concat!(
            "    let end = text.find(\"mod ",
            "tests\").unwrap_or(text.len());"
        ),
        concat!(
            "    let live = &src[..src.find(\"\\n#[cfg(",
            "test)]\\nmod \").unwrap_or(0)];"
        ),
    ] {
        assert!(
            matches(cutting),
            "a line that cuts a file at its first test module went unreported, so \
             the scan is blind to the shape it exists to refuse: {cutting}"
        );
    }

    for innocent in [
        "    let held = strip_test_blocks(&text);",
        "    assert!(!held.contains(\"fn inside()\"));",
        "mod tests {",
    ] {
        assert!(
            !matches(innocent),
            "the scan reports a line that cuts nothing, so it invents findings: \
             {innocent}"
        );
    }
}

#[test]
fn code_a_release_build_leaves_out_is_not_read_as_shipping() {
    let src = "fn before() {}\n\n#[cfg(any(test, debug_assertions))]\npub mod scratch;\n\n\
               #[cfg(any(test, debug_assertions))]\nfn debug_only() {\n    helper();\n}\n\n\
               #[cfg(not(test))]\nfn release_too() {}\n";
    let held = strip_test_blocks(src);
    assert!(held.contains("fn before()"), "{held}");
    assert!(!held.contains("pub mod scratch"), "a debug-only module was kept: {held}");
    assert!(!held.contains("fn debug_only()"), "a debug-only function was kept: {held}");
    assert!(held.contains("fn release_too()"), "code a release build keeps was removed: {held}");
}

#[test]
fn a_test_only_parameter_keeps_the_function_body_it_belongs_to() {
    for parameter in ["#[cfg(test)] checked: impl FnOnce(),", "#[cfg(test)] mut checked: impl FnMut(),", "#[cfg(any(test, debug_assertions))] checked: &dyn Fn(),"] {
        let src = format!("pub fn publish(\n    path: &Path,\n    {parameter}\n) -> bool {{\n    shipping_body(path)\n}}\n\n#[cfg(test)]\nfn inside() {{}}\n");
        let held = strip_test_blocks(&src);
        assert!(held.contains("shipping_body(path)"), "the body after `{parameter}` was discarded as test code:\n{held}");
        assert!(!held.contains("fn inside()"), "a test function survived:\n{held}");
        assert_eq!(held.lines().count(), src.lines().count(), "the line count moved, so every reported line number is wrong:\n{held}");
    }
}
