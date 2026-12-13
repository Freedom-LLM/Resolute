use crate::config::Config;

pub const CONFIG_TABLE: &str = "bash_allowlist";
pub const CONFIG_KEY: &str = "bash_allowlist.commands";

pub static RELEASE: &[&str] = &[
    "cat",
    "ls",
    "grep",
    "head",
    "tail",
    "diff",
    "find",
    "git status",
    "git log",
    "git diff",
    "git branch",
    "wc",
    "file",
    "which",
    "resolute manual",
    "resolute help",
    "echo",
    "pwd",
    "env",
    "whoami",
    "uname",
    "date",
    "ps",
    "top",
    "df",
    "du",
    "free",
    "test",
    "pytest",
    "cargo test",
    "npm test",
    "make test",
    "go test",
];

pub static TEST_RUNNERS: &[&str] = &["pytest", "cargo test", "npm test", "make test", "go test"];

pub static RUNNERS_OF_PROJECT_CODE: &[&str] = &[
    "make", "npm run", "npm exec", "npx", "yarn", "pnpm", "go run", "go build", "go generate", "cargo run", "cargo build", "cargo check", "cargo clippy",
    "mvn", "gradle", "rake", "tox", "nox", "just", "ninja",
    "npm start", "npm t", "npm restart", "cargo bench", "cargo doc", "bundle exec", "poetry run", "uv run", "pipenv run", "bazel", "meson", "cmake --build",
];

pub fn pattern_matches(pattern: &str, command: &str) -> bool {
    let mut wanted = pattern.split_whitespace();
    let mut given = command.split_whitespace();
    match (wanted.next(), given.next()) {
        (None, _) => return true,
        (Some(w), Some(g)) if w.to_lowercase() == g.to_lowercase() => {}
        _ => return false,
    }
    loop {
        match (wanted.next(), given.next()) {
            (None, _) => return true,
            (Some(_), None) => return false,
            (Some(w), Some(g)) if w == g => continue,
            _ => return false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Allowlist {
    entries: Vec<String>,
    chosen: Vec<String>,
}

impl Default for Allowlist {
    fn default() -> Allowlist {
        Allowlist::release()
    }
}

impl Allowlist {
    pub fn release() -> Allowlist {
        Allowlist {
            entries: RELEASE.iter().map(|s| s.to_string()).collect(),
            chosen: Vec::new(),
        }
    }

    pub fn from_config(config: &Config) -> Allowlist {
        let Some(entry) = config.get(CONFIG_KEY) else {
            return Allowlist::release();
        };
        let Some(items) = entry.node.as_array() else {
            return Allowlist::release();
        };

        let mut list = if entry.replaces_default() {
            Allowlist {
                entries: Vec::new(),
                chosen: Vec::new(),
            }
        } else {
            Allowlist::release()
        };

        for item in items {
            if let Some(command) = item.as_str()
                && !command.trim().is_empty()
            {
                if !list.entries.iter().any(|e| e == command) {
                    list.entries.push(command.to_string());
                }
                if !list.chosen.iter().any(|e| e == command) {
                    list.chosen.push(command.to_string());
                }
            }
        }
        list
    }

    pub fn switched_off() -> Allowlist {
        Allowlist {
            entries: Vec::new(),
            chosen: Vec::new(),
        }
    }

    pub fn intersect_commands(&self, other: &Self) -> Self {
        fn both(left: &[String], right: &[String]) -> Vec<String> {
            let mut out = Vec::new();
            for a in left {
                for b in right {
                    let narrower = if pattern_matches(a, b) { Some(b) }
                        else if pattern_matches(b, a) { Some(a) }
                        else { None };
                    if let Some(entry) = narrower && !out.contains(entry) {
                        out.push(entry.clone());
                    }
                }
            }
            out
        }
        Self { entries: both(&self.entries, &other.entries), chosen: both(&self.chosen, &other.chosen) }
    }

    pub fn covers(&self, command: &str) -> bool {
        self.matched(command).is_some()
    }

    pub fn matched(&self, command: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|e| pattern_matches(e, command))
            .map(String::as_str)
            .or_else(|| {
                let executable = crate::context::manual_command::runtime_path()?;
                self.entries.iter().find_map(|entry| {
                    let subcommand = match entry.as_str() {
                        "resolute manual" => "manual",
                        "resolute help" => "help",
                        _ => return None,
                    };
                    let plain = executable.strip_prefix('"').and_then(|path| path.strip_suffix('"'))
                        .filter(|path| path.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"/._-".contains(&byte)));
                    std::iter::once(executable.as_str()).chain(plain).find_map(|spelling| {
                        let prefix = format!("{spelling} {subcommand}");
                        let tail = command.strip_prefix(&prefix)?;
                        (tail.is_empty() || tail.starts_with(char::is_whitespace)).then_some(entry.as_str())
                    })
                })
            })
    }

    pub fn chosen_by_the_operator(&self, command: &str) -> bool {
        self.chosen.iter().any(|e| pattern_matches(e, command))
    }

    pub fn entries(&self) -> &[String] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(crate) fn operator_chosen_single_test_runner(&self, command: &str) -> bool {
        if command.chars().any(|c| (c.is_whitespace() || c.is_control()) && !matches!(c, ' ' | '\t')) || command.contains([';', '&', '|', '<', '>', '$', '`', '\n', '\r']) || !self.chosen_by_the_operator(command) { return false; }
        let Some(runner) = self.matched(command).filter(|entry| TEST_RUNNERS.contains(entry)) else { return false; };
        let Some(program) = runner.split_whitespace().next() else { return false; };
        crate::sandbox::catastrophic::literal_commands(command).is_some_and(|commands| commands.len() == 1 && commands[0].first().map(String::as_str) == Some(program))
    }

    pub fn is_test_runner(&self, command: &str) -> bool {
        self.matched(command)
            .is_some_and(|entry| TEST_RUNNERS.contains(&entry))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config_from(toml: &str) -> Config {
        crate::config::from_str_for_test(toml)
    }

    #[test]
    fn the_command_name_matches_in_any_case_and_its_arguments_do_not() {
        assert!(pattern_matches("ls", "LS -LA"));
        assert!(pattern_matches("git status", "Git status"));
        assert!(!pattern_matches("git status", "git STATUS"), "an argument was matched without its case");
        assert!(!pattern_matches("ls", "lsblk"));
        assert!(Allowlist::release().covers("CAT notes.txt"));
    }

    #[test]
    fn the_release_list_is_the_declared_table() {
        assert_eq!(RELEASE.len(), 33);
        for command in [
            "cat", "ls", "grep", "head", "tail", "diff", "find", "wc", "file", "which", "echo",
            "pwd", "env", "whoami", "uname", "date", "ps", "top", "df", "du", "free", "test",
            "pytest",
        ] {
            assert!(RELEASE.contains(&command), "{command}");
        }
        for phrase in [
            "git status",
            "git log",
            "git diff",
            "git branch",
            "cargo test",
            "npm test",
            "make test",
            "go test",
            "resolute manual",
            "resolute help",
        ] {
            assert!(RELEASE.contains(&phrase), "{phrase}");
        }
    }

    #[test]
    fn no_entry_is_listed_twice() {
        let mut sorted: Vec<&str> = RELEASE.to_vec();
        sorted.sort_unstable();
        let before = sorted.len();
        sorted.dedup();
        assert_eq!(sorted.len(), before);
    }

    #[test]
    fn nothing_that_writes_is_on_the_release_list() {
        for entry in RELEASE {
            assert!(
                !crate::taxonomy::bash::has_write_keyword(entry),
                "{entry} is allowlisted but scans as a write"
            );
        }
    }

    #[test]
    fn a_bare_binary_matches_its_command_with_arguments() {
        let list = Allowlist::release();
        assert!(list.covers("cat src/main.rs"));
        assert!(list.covers("ls -la /tmp"));
        assert!(list.covers("grep -r fn src/"));
    }

    #[test]
    fn a_phrase_matches_only_the_whole_phrase() {
        let list = Allowlist::release();
        assert!(list.covers("git status --short"));
        assert!(list.covers("git log --oneline -20"));
        assert!(!list.covers("git stash"), "not a read");
        assert!(!list.covers("git push"));
    }

    #[test]
    fn a_longer_binary_name_is_not_a_prefix_match() {
        let list = Allowlist::release();
        assert!(!list.covers("psql -c 'drop table users'"));
        assert!(!list.covers("catalog.sh"));
        assert!(!list.covers("diffuse a b"));
    }

    #[test]
    fn git_alone_is_not_allowlisted() {
        let list = Allowlist::release();
        assert!(!list.covers("git"));
        assert!(!list.covers("git commit -m x"));
    }

    #[test]
    fn the_matched_entry_is_reportable() {
        let list = Allowlist::release();
        assert_eq!(list.matched("git log --oneline"), Some("git log"));
        assert_eq!(list.matched("cat x"), Some("cat"));
        assert_eq!(list.matched("cargo build"), None);
    }

    #[test]
    fn an_allowlisted_command_with_a_redirect_is_still_a_write() {
        let list = Allowlist::release();
        assert!(
            list.covers("cat file > output.txt"),
            "the allowlist matches"
        );
        assert_eq!(
            crate::taxonomy::bash::classify_command("cat file > output.txt", &list),
            crate::taxonomy::bash::Outcome::Base(crate::events::ActionClass::Write),
            "and the scan overrides it"
        );
    }

    #[test]
    fn the_test_runners_are_named_not_guessed() {
        assert!(RELEASE.contains(&"test"));
        assert!(!TEST_RUNNERS.contains(&"test"));

        let list = Allowlist::release();
        assert!(list.is_test_runner("pytest -q"));
        assert!(list.is_test_runner("cargo test --release"));
        assert!(!list.is_test_runner("test -f x"));
    }

    #[test]
    fn a_command_this_list_does_not_cover_is_not_its_test_runner() {
        let restricted = Allowlist::from_config(&config_from("[bash_allowlist]\ncommands = [\"cat\"]\n"));
        assert!(restricted.covers("cat x"));
        assert!(!restricted.is_test_runner("cargo test"));
        assert!(Allowlist::release().is_test_runner("cargo test"));
    }

    #[test]
    fn a_test_run_after_a_write_is_verification() {
        use crate::events::ActionClass;
        use crate::taxonomy::{Call, Element, WriteHistory, classify, pathless_anchor};

        struct Wrote;
        impl WriteHistory for Wrote {
            fn wrote_before(&self, _path: &str, _seq: u64) -> bool {
                false
            }
            fn wrote_anything_before(&self, _seq: u64) -> bool {
                true
            }
        }
        struct Fresh;
        impl WriteHistory for Fresh {
            fn wrote_before(&self, _path: &str, _seq: u64) -> bool {
                false
            }
            fn wrote_anything_before(&self, _seq: u64) -> bool {
                false
            }
        }

        let list = Allowlist::release();
        let bash = |command: &str| {
            let mut args = serde_json::Map::new();
            args.insert("command".into(), serde_json::json!(command));
            args
        };
        let call = |seq, command: &str| Call {
            seq,
            tool: "Bash".into(),
            elements: vec![Element {
                base: ActionClass::Evidence,
                anchor: pathless_anchor("Bash", &bash(command), &list),
            }],
        };

        assert_eq!(
            classify(&call(3, "cargo test"), &Fresh),
            Some(ActionClass::Evidence)
        );
        assert_eq!(
            classify(&call(9, "cargo test"), &Wrote),
            Some(ActionClass::Verification)
        );
        assert_eq!(
            classify(&call(9, "whoami"), &Wrote),
            Some(ActionClass::Evidence)
        );
    }

    #[test]
    fn the_operator_can_add_full_command_strings() {
        let list = Allowlist::from_config(&config_from(
            "[bash_allowlist]\ncommands = [\"+docker ps\", \"+kubectl get\"]\n",
        ));
        assert!(list.covers("docker ps -a"));
        assert!(list.covers("kubectl get pods"));
        assert!(list.covers("cat x"), "the release list is still there");
    }

    #[test]
    fn an_operator_addition_does_not_cover_its_dangerous_siblings() {
        let list = Allowlist::from_config(&config_from(
            "[bash_allowlist]\ncommands = [\"+docker ps\"]\n",
        ));
        assert!(!list.covers("docker rm container"));
        assert_eq!(
            crate::taxonomy::bash::classify_command("docker rm container", &list),
            crate::taxonomy::bash::Outcome::Base(crate::events::ActionClass::Write)
        );
    }

    #[test]
    fn a_bare_array_replaces_the_whole_allowlist() {
        let list = Allowlist::from_config(&config_from(
            "[bash_allowlist]\ncommands = [\"docker ps\"]\n",
        ));
        assert_eq!(list.len(), 1);
        assert!(list.covers("docker ps -a"));
        assert!(!list.covers("cat x"), "the release list is gone");
    }

    #[test]
    fn an_operator_shrinking_the_allowlist_actually_gets_it() {
        let list = Allowlist::from_config(&config_from(
            "[bash_allowlist]\ncommands = [\"cat\", \"ls\"]\n",
        ));
        assert_eq!(list.len(), 2);
        assert!(!list.covers("pytest"));
        assert!(!list.covers("git status"));
    }

    #[test]
    fn an_absent_config_leaves_the_release_list_alone() {
        let list = Allowlist::from_config(&config_from(""));
        assert_eq!(list.len(), RELEASE.len());
    }

    #[test]
    fn a_duplicate_addition_is_not_added_twice() {
        let list = Allowlist::from_config(&config_from(
            "[bash_allowlist]\ncommands = [\"+cat\", \"+docker ps\"]\n",
        ));
        assert_eq!(list.len(), RELEASE.len() + 1);
    }

    #[test]
    fn a_mode_can_switch_the_allowlist_off_entirely() {
        assert!(Allowlist::release().covers("cat x"), "the control failed");
        let disabled = Allowlist::switched_off();
        assert!(disabled.is_empty());
        assert!(!disabled.covers("cat x"));
        assert!(!disabled.chosen_by_the_operator("cat x"));
    }

    #[test]
    fn both_names_are_keys_the_loader_declares() {
        assert!(
            crate::config::schema::is_declared(CONFIG_TABLE),
            "the table is not declared, so an operator setting it changes nothing"
        );
        assert!(
            crate::config::schema::is_declared(CONFIG_KEY),
            "the key is not declared, so an operator setting it changes nothing"
        );
        assert!(
            CONFIG_KEY.starts_with(&format!("{CONFIG_TABLE}.")),
            "the key is not inside the table it is named after"
        );
        assert!(!crate::config::schema::is_declared(
            "bash_allowlist.no_such_key"
        ));
    }
    #[test]
    fn command_intersections_keep_only_common_prefixes_and_operator_choices() {
        let broad = Allowlist::from_config(&config_from("[bash_allowlist]\ncommands = ['git', 'echo']\n"));
        let narrow = Allowlist::from_config(&config_from("[bash_allowlist]\ncommands = ['git status', 'ls']\n"));
        for both in [broad.intersect_commands(&narrow), narrow.intersect_commands(&broad)] {
            assert!(both.covers("git status --short"));
            assert!(both.chosen_by_the_operator("git status --short"));
            assert!(!both.covers("git push"));
            assert!(!both.covers("echo value"));
            assert!(!both.covers("ls"));
            assert!(!both.intersect_commands(&broad).covers("git push"));
        }
        let release = Allowlist::release().intersect_commands(&broad);
        assert!(release.covers("git status"));
        assert!(!release.chosen_by_the_operator("git status"));
        assert!(!release.covers("git push"));
    }

}
