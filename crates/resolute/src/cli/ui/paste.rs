use std::path::{Path, PathBuf};

pub const DEFAULT_LINE_THRESHOLD: usize = 5;

pub const DEFAULT_CHAR_THRESHOLD: usize = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Thresholds {
    pub lines: usize,
    pub chars: usize,
}

impl Default for Thresholds {
    fn default() -> Thresholds {
        Thresholds {
            lines: DEFAULT_LINE_THRESHOLD,
            chars: DEFAULT_CHAR_THRESHOLD,
        }
    }
}

impl Thresholds {
    pub fn from_config(config: Option<&crate::config::Config>) -> Thresholds {
        let mut thresholds = Thresholds::default();
        let Some(config) = config else {
            return thresholds;
        };
        if let Some(lines) = config
            .get("paste_collapse_threshold")
            .and_then(|e| e.node.as_integer())
            .and_then(|n| usize::try_from(n).ok())
        {
            thresholds.lines = lines;
        }
        if let Some(chars) = config
            .get("paste_collapse_char_threshold")
            .and_then(|e| e.node.as_integer())
            .and_then(|n| usize::try_from(n).ok())
        {
            thresholds.chars = chars;
        }
        thresholds
    }

    pub fn collapses(&self, content: &str) -> bool {
        if content.starts_with('/') {
            return false;
        }
        let newlines = content.matches('\n').count();
        (self.lines > 0 && newlines >= self.lines)
            || (self.chars > 0 && content.chars().count() >= self.chars)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Collapsed {
    pub index: usize,
    pub path: PathBuf,
    pub lines: usize,
    lease: Option<std::sync::Arc<crate::storage::drafts::DraftFile>>,
}

pub const PLACEHOLDER_PREFIX: &str = "[Pasted text #";

pub const PLACEHOLDER_ARROW: &str = "-> ";

impl Collapsed {
    pub fn placeholder(&self) -> String {
        format!(
            "{PLACEHOLDER_PREFIX}{}: {} lines {PLACEHOLDER_ARROW}{}]",
            self.index,
            self.lines,
            self.path.display()
        )
    }
}

pub fn paste_dir(data_root: &Path) -> PathBuf {
    data_root.join("pastes")
}

pub fn paste_filename(index: usize, hhmmss: &str) -> String {
    format!("paste_{index}_{hhmmss}.txt")
}

pub fn line_count(content: &str) -> usize {
    if content.is_empty() {
        return 0;
    }
    content.lines().count()
}

pub fn collapse(
    content: &str,
    index: usize,
    data_root: &Path,
    hhmmss: &str,
) -> std::io::Result<Collapsed> {
    let dir = paste_dir(data_root);
    let lease = std::sync::Arc::new(crate::storage::drafts::DraftFile::create_named(&dir, content, &paste_filename(index, hhmmss))?);
    let path = lease.path().to_path_buf();
    Ok(Collapsed {
        index,
        path,
        lines: line_count(content),
        lease: Some(lease),
    })
}

pub fn expand(input: &str, held: &[Collapsed]) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find(PLACEHOLDER_PREFIX) {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let Some(end) = tail.find(']') else {
            out.push_str(tail);
            return out;
        };
        let placeholder = &tail[..=end];
        match placeholder_path(placeholder).filter(|path| held.iter().any(|kept| &kept.path == path)).and_then(|p| std::fs::read_to_string(p).ok()) {
            Some(content) => out.push_str(&content),
            None => out.push_str(placeholder),
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

fn placeholder_path(placeholder: &str) -> Option<PathBuf> {
    let after = placeholder.split_once(PLACEHOLDER_ARROW)?.1;
    let path = after.strip_suffix(']')?;
    if path.is_empty() {
        return None;
    }
    Some(PathBuf::from(path))
}

#[cfg(test)]
mod tests {

    use super::*;

    fn tmpdir(name: &str) -> PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-paste-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_defaults_are_the_declared_numbers() {
        let t = Thresholds::default();
        assert_eq!(t.lines, 5);
        assert_eq!(t.chars, 2000);
    }

    #[test]
    fn a_short_paste_stays_in_the_input() {
        let t = Thresholds::default();
        assert!(!t.collapses("one\ntwo\nthree"));
        assert!(!t.collapses("a single line"));
    }

    #[test]
    fn five_newlines_collapses() {
        let t = Thresholds::default();
        assert!(!t.collapses(&"x\n".repeat(4)));
        assert!(t.collapses(&"x\n".repeat(5)));
    }

    #[test]
    fn a_long_single_line_collapses_on_the_character_threshold() {
        let t = Thresholds::default();
        let json = format!("{{\"k\":\"{}\"}}", "v".repeat(3000));
        assert_eq!(json.matches('\n').count(), 0);
        assert!(t.collapses(&json));
    }

    #[test]
    fn either_threshold_can_be_disabled_with_zero() {
        let no_lines = Thresholds {
            lines: 0,
            chars: 2000,
        };
        assert!(!no_lines.collapses(&"x\n".repeat(50)));
        assert!(no_lines.collapses(&"x".repeat(2000)));

        let no_chars = Thresholds { lines: 5, chars: 0 };
        assert!(!no_chars.collapses(&"x".repeat(100_000)));
        assert!(no_chars.collapses(&"x\n".repeat(5)));
    }

    #[test]
    fn both_disabled_means_nothing_ever_collapses() {
        let off = Thresholds { lines: 0, chars: 0 };
        assert!(!off.collapses(&"x\n".repeat(500)));
    }

    #[test]
    fn a_slash_command_is_never_collapsed_however_long() {
        let t = Thresholds::default();
        let long_command = format!("/skills install {}", "a".repeat(5000));
        assert!(!t.collapses(&long_command));
        assert!(!t.collapses(&format!("/prompt\n{}", "line\n".repeat(50))));
    }

    #[test]
    fn line_counting_ignores_a_trailing_newline() {
        assert_eq!(line_count(""), 0);
        assert_eq!(line_count("one"), 1);
        assert_eq!(line_count("one\ntwo"), 2);
        assert_eq!(line_count("one\ntwo\n"), 2);
    }

    #[test]
    fn the_placeholder_is_the_declared_shape_in_ascii() {
        let collapsed = Collapsed {
            lease: None,
            index: 1,
            path: PathBuf::from("/home/user/.resolute/pastes/paste_1_143005.txt"),
            lines: 87,
        };
        assert_eq!(
            collapsed.placeholder(),
            "[Pasted text #1: 87 lines -> /home/user/.resolute/pastes/paste_1_143005.txt]"
        );
        assert!(collapsed.placeholder().is_ascii());
    }

    #[test]
    fn the_paths_are_the_declared_layout() {
        let data_root = Path::new("/home/user/.resolute");
        assert_eq!(
            paste_dir(data_root),
            PathBuf::from("/home/user/.resolute/pastes")
        );
        assert_eq!(paste_filename(3, "143005"), "paste_3_143005.txt");
    }

    #[test]
    fn collapsing_writes_the_content_verbatim() {
        let home = tmpdir("collapse");
        let content = "line one\nline two\nline three\n";
        let collapsed = collapse(content, 1, &home, "120000").unwrap();
        assert_eq!(std::fs::read_to_string(&collapsed.path).unwrap(), content);
        assert_eq!(collapsed.lines, 3);
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn expansion_replaces_the_placeholder_with_the_file_contents() {
        let home = tmpdir("expand");
        let content = "SECRET PLAN\nstep one\n";
        let collapsed = collapse(content, 1, &home, "120000").unwrap();
        let typed = format!("please review {}", collapsed.placeholder());
        assert_eq!(expand(&typed, std::slice::from_ref(&collapsed)), format!("please review {content}"));
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn several_placeholders_in_one_message_all_expand() {
        let home = tmpdir("multi");
        let a = collapse("AAA", 1, &home, "120000").unwrap();
        let b = collapse("BBB", 2, &home, "120001").unwrap();
        let typed = format!("{} and {}", a.placeholder(), b.placeholder());
        assert_eq!(expand(&typed, &[a, b]), "AAA and BBB");
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_placeholder_this_screen_did_not_collapse_stays_text() {
        let home = tmpdir("typed");
        let secret = home.join("secret.txt");
        std::fs::write(&secret, "PRIVATE KEY MATERIAL").unwrap();
        let typed = format!("[Pasted text #1: 1 lines -> {}]", secret.display());
        assert_eq!(expand(&typed, &[]), typed);
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_placeholder_whose_file_is_gone_is_left_alone() {
        let missing = "[Pasted text #9: 4 lines -> /nonexistent/paste_9_000000.txt]";
        assert_eq!(expand(missing, &[]), missing);
    }

    #[test]
    fn text_with_no_placeholder_passes_through_unchanged() {
        let plain = "just an ordinary message with [brackets] in it";
        assert_eq!(expand(plain, &[]), plain);
    }

    #[test]
    fn expand_reads_back_exactly_what_collapse_wrote() {
        let dir = tmpdir("writeread");
        let body = "line one\nline two\nline three\nline four\nline five\n";
        let collapsed = collapse(body, 1, &dir, "120000").unwrap();
        let placeholder = collapsed.placeholder();
        assert!(placeholder.starts_with(PLACEHOLDER_PREFIX), "{placeholder}");
        assert_eq!(
            expand(&format!("look at this: {placeholder}"), std::slice::from_ref(&collapsed)),
            format!("look at this: {body}")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_truncated_placeholder_does_not_eat_the_rest_of_the_message() {
        let broken = "before [Pasted text #1: 3 lines -> /tmp/x.txt but no close";
        assert_eq!(expand(broken, &[]), broken);
    }

    #[test]
    fn expansion_is_the_inverse_of_collapse_for_the_content_that_round_trips() {
        let home = tmpdir("roundtrip");
        let original = "fn main() {\n    println!(\"hi\");\n}\n".repeat(30);
        assert!(Thresholds::default().collapses(&original));
        let collapsed = collapse(&original, 1, &home, "235959").unwrap();
        assert_eq!(expand(&collapsed.placeholder(), std::slice::from_ref(&collapsed)), original);
        std::fs::remove_dir_all(&home).unwrap();
    }
}
