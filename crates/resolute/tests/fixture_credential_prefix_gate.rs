use std::path::{Path, PathBuf};

const SHAPE_FIXTURES: &[&str] = &[
    "src/sandbox/redaction.rs",
    "src/cli/audit_cmd.rs",
    "src/security/injection.rs",
    "src/tools/scan.rs",
    "src/agents/slack.rs",
    "tests/redaction_allow_gate.rs",
    "tests/redaction_write_gate.rs",
    "tests/sandbox_escape_gate.rs",
    "src/security/secrets.rs",
    "src/mcp/stdio.rs",
    "tests/mcp_client_sse_transport_gate.rs",
    "tests/mcp_client_websocket_transport_gate.rs",
    "tests/a_refusal_and_a_confirmation_name_the_file_they_mean_gate.rs",
];

fn collect_fixture_rust_sources(root: &Path, paths: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_fixture_rust_sources(&path, paths);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            paths.push(path);
        }
    }
}

fn product_credential_literals(text: &str, pattern: &regex::Regex, exclude_test_modules: bool) -> usize {
    use syn::visit::Visit;
    struct ProductLiterals<'a> {
        pattern: &'a regex::Regex,
        exclude_test_modules: bool,
        found: usize,
    }
    impl<'ast> Visit<'ast> for ProductLiterals<'_> {
        fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
            if self.exclude_test_modules && module.attrs.iter().any(|attribute| {
                attribute.path().is_ident("cfg")
                    && attribute.parse_args::<syn::Ident>().is_ok_and(|name| name == "test")
            }) {
                return;
            }
            syn::visit::visit_item_mod(self, module);
        }

        fn visit_macro(&mut self, expression: &'ast syn::Macro) {
            fn visit_tokens(mut cursor: syn::buffer::Cursor<'_>, literals: &mut ProductLiterals<'_>) {
                while !cursor.eof() {
                    if let Some((inside, _, _, next)) = cursor.any_group() {
                        visit_tokens(inside, literals);
                        cursor = next;
                    } else if let Some((literal, next)) = cursor.literal() {
                        if let Ok(literal) = syn::parse_str::<syn::Lit>(&literal.to_string()) {
                            literals.visit_lit(&literal);
                        }
                        cursor = next;
                    } else if let Some((_, next)) = cursor.token_tree() {
                        cursor = next;
                    } else {
                        break;
                    }
                }
            }
            let tokens = syn::buffer::TokenBuffer::new2(expression.tokens.clone());
            visit_tokens(tokens.begin(), self);
        }

        fn visit_lit(&mut self, literal: &'ast syn::Lit) {
            let value = match literal {
                syn::Lit::Str(value) => value.value(),
                syn::Lit::ByteStr(value) => String::from_utf8_lossy(&value.value()).into_owned(),
                _ => return,
            };
            self.found += usize::from(self.pattern.is_match(&value));
        }
    }
    let source = syn::parse_file(text).expect("the credential source must parse before its fixtures can be excluded");
    let mut literals = ProductLiterals { pattern, exclude_test_modules, found: 0 };
    literals.visit_file(&source);
    literals.found
}

fn credential_findings(relative: &str, text: &str, pattern: &regex::Regex) -> Vec<String> {
    if SHAPE_FIXTURES.contains(&relative) {
        return Vec::new();
    }
    if relative == "src/projects/credentials.rs" {
        return (0..product_credential_literals(text, pattern, true))
            .map(|index| format!("{relative}: product credential literal {}", index + 1))
            .collect();
    }
    let mut found: Vec<String> = text.lines().enumerate().filter(|(_, line)| pattern.is_match(line))
        .map(|(index, _)| format!("{relative}:{}", index + 1)).collect();
    if found.is_empty() {
        found.extend((0..product_credential_literals(text, pattern, false))
            .map(|index| format!("{relative}: decoded credential literal {}", index + 1)));
    }
    found
}

#[test]
fn credential_fixture_exemptions_leave_product_literals_visible() {
    let credential = format!("{}{}{}", "gh", "p_", "x".repeat(24));
    let pattern = regex::Regex::new(resolute::sandbox::redaction::PATTERN_ROWS.iter().find(|(kind, _)| *kind == "github_token").unwrap().1).unwrap();
    assert!(pattern.is_match(&credential), "the control must match a vendor credential");
    let findings = |source: &str| credential_findings("src/projects/credentials.rs", source, &pattern).len();
    let source = format!("const BEFORE: &str = {credential:?};\n#[cfg(test)] mod fixtures {{ const FIXTURE: &str = {credential:?}; }}\nconst AFTER: &str = {credential:?};");
    assert_eq!(findings(&format!("fn product() {{ render!({{ key: {credential:?} }}); }}")), 1, "product macro literals must remain visible");
    assert_eq!(findings(&source), 2, "product literals on either side of a fixture module must remain visible");
    assert_eq!(findings(&format!("mod ordinary {{ const VALUE: &str = {credential:?}; }}")), 1, "an ordinary module must remain visible");
    assert_eq!(findings(&format!("#[cfg(test)] mod fixtures {{ const VALUE: &str = {credential:?}; }}")), 0, "credential shape fixtures must remain exempt");
    assert!(credential_findings("src/sandbox/redaction.rs", &source, &pattern).is_empty(), "the existing shape-fixture exclusion must remain effective");
}

#[test]
fn escaped_fixture_literals_are_checked_without_losing_raw_source_checks() {
    let credential = format!("{}{}{}", "gh", "p_", "x".repeat(24));
    let pattern = regex::Regex::new(resolute::sandbox::redaction::PATTERN_ROWS.iter().find(|(kind, _)| *kind == "github_token").unwrap().1).unwrap();
    for literal in ["", "b"] {
        let split = format!("{}{}{}    {}", &credential[..8], '\\', '\n', &credential[8..]);
        let source = format!(r#"#[cfg(test)] mod fixtures {{ const VALUE: &[u8] = {literal}"{split}"; }}"#);
        assert!(!pattern.is_match(&source), "the escaped control must not match raw source");
        assert_eq!(credential_findings("src/session/turn.rs", &source, &pattern).len(), 1, "a decoded fixture credential must remain visible");
    }
    let raw = format!("{}{} {credential}\nconst PUBLIC: &str = \"ordinary\";", '/', '/');
    assert_eq!(credential_findings("src/session/turn.rs", &raw, &pattern).len(), 1, "raw source comments must remain checked");
    assert!(credential_findings("src/session/turn.rs", "const PUBLIC: &str = \"ordinary\";", &pattern).is_empty());
}

#[test]
fn ordinary_fixture_literals_do_not_look_like_vendor_credentials() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    const NOT_A_VENDOR_SHAPE: &[&str] = &["generic_secret", "signed_url"];
    let shapes: Vec<String> = resolute::sandbox::redaction::PATTERN_ROWS
        .iter()
        .filter(|(kind, _)| !NOT_A_VENDOR_SHAPE.contains(kind))
        .map(|(_, shape)| (*shape).to_string())
        .collect();
    assert!(
        resolute::sandbox::redaction::PATTERN_ROWS
            .iter()
            .any(|(kind, _)| NOT_A_VENDOR_SHAPE.contains(kind)),
        "this gate excludes shapes that match an ordinary assignment rather than a \
         vendor prefix, and the table no longer holds any of them - so the exclusion \
         is either stale or silently dropping a shape that should be read"
    );
    assert!(
        shapes.len() >= 12,
        "the shape table reads as {} rows, so a literal that matches none of them \
         says nothing",
        shapes.len()
    );
    let pattern = regex::Regex::new(&format!("({})", shapes.join("|"))).unwrap();
    let mut paths = Vec::new();
    collect_fixture_rust_sources(&root.join("src"), &mut paths);
    collect_fixture_rust_sources(&root.join("tests"), &mut paths);
    paths.sort();
    let mut found = Vec::new();
    for path in paths {
        let relative = path.strip_prefix(root).unwrap().to_str().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        found.extend(credential_findings(relative, &text, &pattern));
    }
    assert!(found.is_empty(), "ordinary fixtures retain credential prefixes:\n{}", found.join("\n"));
}
