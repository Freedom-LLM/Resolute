use crate::events::ActionClass;
use crate::taxonomy::allowlist::Allowlist;
use crate::taxonomy::worst_match_wins;

pub const ALLOWLIST_REQUIRES_READ_ONLY_COMMAND: bool = true;

pub static REDIRECT_OPERATORS: &[&str] = &[">", ">>"];

pub static WRITE_KEYWORDS: &[&str] = &[
    "rm",
    "mkdir",
    "mv",
    "cp",
    "chmod",
    "chown",
    "kill",
    "pkill",
    "systemctl",
    "apt",
    "pip install",
    "npm install",
];

pub const MAX_SUBSTITUTION_DEPTH: usize = 8;

pub fn normalize(command: &str) -> String {
    let mut tokens = command.split_whitespace();
    let Some(first) = tokens.next() else {
        return String::new();
    };
    let mut out = first.to_lowercase();
    for token in tokens {
        out.push(' ');
        out.push_str(token);
    }
    out
}

pub fn allowlisted(allowlist: &Allowlist, normalized: &str) -> bool {
    crate::sandbox::classifier::on_allowlist(normalized, allowlist)
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    let is_boundary = |c: Option<char>| match c {
        None => true,
        Some(c) => !c.is_alphanumeric() && c != '_' && c != '-' && c != '.',
    };
    let mut from = 0;
    while let Some(found) = haystack[from..].find(needle) {
        let start = from + found;
        let end = start + needle.len();
        let before = haystack[..start].chars().next_back();
        let after = haystack[end..].chars().next();
        if is_boundary(before) && is_boundary(after) {
            return true;
        }
        from = start + 1;
        if from >= haystack.len() {
            break;
        }
    }
    false
}

pub fn has_write_keyword(command: &str) -> bool {
    if crate::sandbox::classifier::has_write_redirect(command) {
        return true;
    }
    let lowered = command.to_lowercase();
    WRITE_KEYWORDS
        .iter()
        .any(|keyword| match keyword.split_once(' ') {
            Some(_) => lowered.contains(keyword),
            None => contains_word(&lowered, keyword),
        })
}

pub fn extract_substitutions(command: &str) -> Vec<String> {
    let mut found = Vec::new();
    let bytes = command.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'$' && bytes.get(i + 1) == Some(&b'(') {
            let start = i + 2;
            let mut depth = 1;
            let mut j = start;
            while j < bytes.len() {
                match bytes[j] {
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            if depth == 0 {
                if let Some(inner) = command.get(start..j) {
                    found.push(inner.to_string());
                }
                i = j + 1;
                continue;
            }
            break;
        }
        if bytes[i] == b'`' {
            if let Some(offset) = command[i + 1..].find('`') {
                found.push(command[i + 1..i + 1 + offset].to_string());
                i = i + 1 + offset + 1;
                continue;
            }
            break;
        }
        i += 1;
    }
    found
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Base(ActionClass),
    FallThrough,
}

impl Outcome {
    pub fn or_fail_safe(self) -> ActionClass {
        match self {
            Outcome::Base(class) => class,
            Outcome::FallThrough => ActionClass::Write,
        }
    }
}

pub fn classify_command(command: &str, allowlist: &Allowlist) -> Outcome {
    classify_at_depth(command, allowlist, 0)
}

fn classify_at_depth(command: &str, allowlist: &Allowlist, depth: usize) -> Outcome {
    if depth > MAX_SUBSTITUTION_DEPTH {
        return Outcome::FallThrough;
    }
    let normalized = normalize(command);
    if normalized.is_empty() {
        return Outcome::FallThrough;
    }

    let writes = has_write_keyword(&normalized);
    if ALLOWLIST_REQUIRES_READ_ONLY_COMMAND && writes {
        return Outcome::Base(ActionClass::Write);
    }

    let exact_running_executable = crate::context::manual_command::runtime_path()
        .is_some_and(|executable| command.strip_prefix(&executable).is_some_and(|tail| tail.starts_with(char::is_whitespace)));
    if allowlisted(allowlist, if exact_running_executable { command } else { &normalized }) {
        return Outcome::Base(ActionClass::Evidence);
    }

    if writes {
        return Outcome::Base(ActionClass::Write);
    }

    let inner: Vec<ActionClass> = extract_substitutions(&normalized)
        .iter()
        .filter_map(|sub| match classify_at_depth(sub, allowlist, depth + 1) {
            Outcome::Base(class) => Some(class),
            Outcome::FallThrough => None,
        })
        .collect();
    if let Some(worst) = worst_match_wins(inner)
        && worst == ActionClass::Write
    {
        return Outcome::Base(ActionClass::Write);
    }

    Outcome::FallThrough
}

#[cfg(test)]
mod tests {
    use super::*;

    fn class_of(command: &str) -> Outcome {
        classify_command(command, &Allowlist::release())
    }

    fn is_write(command: &str) -> bool {
        class_of(command) == Outcome::Base(ActionClass::Write)
    }

    fn is_evidence(command: &str) -> bool {
        class_of(command) == Outcome::Base(ActionClass::Evidence)
    }

    #[test]
    fn only_the_first_token_is_lowercased() {
        assert_eq!(normalize("LS -LA"), "ls -LA");
        assert_eq!(normalize("CAT SomeFile.TXT"), "cat SomeFile.TXT");
        assert_eq!(normalize("GREP -i Foo"), "grep -i Foo");
    }

    #[test]
    fn whitespace_collapses() {
        assert_eq!(normalize("ls    -la"), "ls -la");
        assert_eq!(normalize("  cat   a.txt   b.txt  "), "cat a.txt b.txt");
        assert_eq!(normalize("cat\ta.txt"), "cat a.txt");
    }

    #[test]
    fn an_empty_command_normalizes_to_nothing_and_falls_through() {
        assert_eq!(normalize(""), "");
        assert_eq!(normalize("   "), "");
        assert_eq!(class_of(""), Outcome::FallThrough);
        assert_eq!(class_of("   ").or_fail_safe(), ActionClass::Write);
    }

    #[test]
    fn every_command_in_a_line_must_be_on_the_allowlist() {
        assert!(is_evidence("cat a | grep b"), "the control failed");
        for command in ["cat a; ./deploy.sh", "cat a | sh", "env FOO=1 ./deploy.sh", "echo $(./deploy.sh)", "find . -exec ./x {} +"] {
            assert!(!is_evidence(command), "`{command}` is read as evidence because it starts with an allowlisted word");
        }
    }

    #[test]
    fn aliases_are_never_resolved() {
        assert_eq!(class_of("ll"), Outcome::FallThrough);
        assert_eq!(class_of("gs"), Outcome::FallThrough);
        assert_eq!(
            class_of("ll").or_fail_safe(),
            ActionClass::Write,
            "and the floor holds"
        );
    }

    #[test]
    fn the_allowlisted_commands_are_evidence() {
        for command in [
            "cat src/main.rs",
            "ls -la",
            "grep -r fn src/",
            "head -20 log.txt",
            "tail -f log.txt",
            "diff a b",
            "find . -name '*.rs'",
        ] {
            assert!(is_evidence(command), "{command}");
        }
    }

    #[test]
    fn shell_git_calls_require_execution_approval() {
        for command in ["git status", "git log --oneline", "git diff HEAD"] {
            assert!(!is_evidence(command), "{command}");
        }
        for command in ["git commit -m x", "git push", "git reset --hard"] {
            assert!(!is_evidence(command), "{command}");
        }
    }

    #[test]
    fn case_variation_does_not_dodge_the_allowlist() {
        assert!(is_evidence("LS -la"));
        assert!(is_evidence("Cat file.txt"));
        assert!(!is_evidence("GIT status"));
    }

    #[test]
    fn a_write_keyword_anywhere_makes_the_whole_command_write() {
        for command in [
            "for i in *.py; do rm $i; done",
            "ls -la && rm -rf build",
            "echo hello; mkdir newdir",
            "find . -name '*.tmp' -exec rm {} ;",
            "systemctl restart nginx",
            "chmod 777 secrets",
        ] {
            assert!(is_write(command), "{command}");
        }
    }

    #[test]
    fn a_redirect_makes_a_read_command_a_write() {
        assert!(is_write("cat secret.txt > /tmp/leak"));
        assert!(is_write("echo pwned > /etc/motd"));
        assert!(is_write("ls -la >> listing.txt"));
    }

    #[test]
    fn a_comparison_is_not_a_redirect() {
        assert!(!crate::sandbox::classifier::has_write_redirect("test 5 -gt 3"));
        assert!(!crate::sandbox::classifier::has_write_redirect("awk '$1 >= 5'"));
        assert!(!crate::sandbox::classifier::has_write_redirect("ls"));
    }

    #[test]
    fn a_keyword_inside_a_longer_word_is_not_a_keyword() {
        assert!(!contains_word("confirm the change", "rm"));
        assert!(!contains_word("npm run build", "rm"));
        assert!(!contains_word("cat format.sh", "rm"));
        assert!(contains_word("rm -rf build", "rm"));
        assert!(contains_word("ls && rm x", "rm"));
    }

    #[test]
    fn reading_a_file_whose_name_contains_a_keyword_is_still_a_read() {
        assert!(is_evidence("cat format.sh"));
        assert!(is_evidence("grep -r confirm src/"));
        assert!(is_evidence("cat src/removal_policy.md"));
    }

    #[test]
    fn the_two_word_keywords_need_both_words() {
        assert!(is_write("pip install requests"));
        assert!(is_write("npm install --save-dev vitest"));
        assert_eq!(class_of("pip list"), Outcome::FallThrough);
        assert!(!is_evidence("npm test"));
    }

    #[test]
    fn the_keyword_list_is_the_declared_one() {
        let expect = [
            "rm",
            "mkdir",
            "mv",
            "cp",
            "chmod",
            "chown",
            "kill",
            "pkill",
            "systemctl",
            "apt",
            "pip install",
            "npm install",
        ];
        assert_eq!(WRITE_KEYWORDS, &expect);
    }

    #[test]
    fn a_write_hidden_in_a_substitution_is_found() {
        assert!(is_write("x=$(rm file)"));
        assert!(is_write("echo $(rm -rf build)"));
    }

    #[test]
    fn a_write_hidden_in_backticks_is_found() {
        assert!(is_write("x=`rm file`"));
        assert!(is_write("echo `chmod 777 f`"));
    }

    #[test]
    fn substitutions_are_extracted_not_parsed() {
        assert_eq!(extract_substitutions("x=$(rm file)"), vec!["rm file"]);
        assert_eq!(extract_substitutions("a `ls` b `pwd`"), vec!["ls", "pwd"]);
        assert_eq!(
            extract_substitutions("$(echo one) and $(echo two)"),
            vec!["echo one", "echo two"]
        );
    }

    #[test]
    fn nested_substitutions_extract_the_whole_body_and_recurse() {
        assert_eq!(
            extract_substitutions("$(echo $(rm f))"),
            vec!["echo $(rm f)"]
        );
        assert!(is_write("x=$(echo $(rm f))"));
    }

    #[test]
    fn an_unbalanced_substitution_does_not_hang_or_panic() {
        for command in ["x=$(rm file", "x=`rm file", "$(", "`", "$((("] {
            let outcome = class_of(command);
            assert!(
                matches!(outcome, Outcome::FallThrough | Outcome::Base(_)),
                "{command}"
            );
        }
        assert_eq!(extract_substitutions("x=$(rm file"), Vec::<String>::new());
    }

    #[test]
    fn substitution_recursion_is_bounded() {
        let mut command = String::from("rm f");
        for _ in 0..40 {
            command = format!("$({command})");
        }
        let outcome = class_of(&format!("x={command}"));
        assert!(matches!(
            outcome,
            Outcome::FallThrough | Outcome::Base(ActionClass::Write)
        ));
    }

    #[test]
    fn a_read_inside_a_substitution_leaves_the_command_unclassified() {
        assert_eq!(class_of("x=$(ls)"), Outcome::FallThrough);
    }

    #[test]
    fn an_unknown_command_falls_through_to_the_pipeline() {
        for command in ["cargo build", "make lint", "./configure", "python x.py"] {
            assert_eq!(class_of(command), Outcome::FallThrough, "{command}");
        }
    }

    #[test]
    fn the_floor_is_write() {
        assert_eq!(Outcome::FallThrough.or_fail_safe(), ActionClass::Write);
        assert_eq!(
            Outcome::Base(ActionClass::Evidence).or_fail_safe(),
            ActionClass::Evidence
        );
        assert!(ActionClass::Write.prompts_by_default());
    }

    #[test]
    fn the_sub_classifier_never_returns_verification() {
        for command in [
            "cat x",
            "ls",
            "rm f",
            "git status",
            "cargo build",
            "x=$(rm f)",
        ] {
            assert_ne!(
                class_of(command),
                Outcome::Base(ActionClass::Verification),
                "{command}"
            );
        }
    }

    #[test]
    fn a_base_evidence_verdict_still_reaches_positional_adjustment() {
        use crate::taxonomy::{Call, Element, WriteHistory};

        struct WroteIt;
        impl WriteHistory for WroteIt {
            fn wrote_before(&self, path: &str, _seq: u64) -> bool {
                path == "src/auth.py"
            }
            fn wrote_anything_before(&self, _seq: u64) -> bool {
                true
            }
        }

        let base = class_of("cat src/auth.py").or_fail_safe();
        assert_eq!(base, ActionClass::Evidence);

        let call = Call {
            seq: 20,
            tool: "Bash".into(),
            elements: vec![Element::at(base, "src/auth.py")],
        };
        assert_eq!(
            crate::taxonomy::classify(&call, &WroteIt),
            Some(ActionClass::Verification)
        );
    }
}
