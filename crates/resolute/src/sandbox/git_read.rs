use std::process::Command;

const SETTINGS: &[(&str, &str)] = &[
    ("core.fsmonitor", "false"),
    ("core.hooksPath", "/dev/null"),
    ("core.pager", "cat"),
    ("pager.status", "false"),
    ("pager.log", "false"),
    ("pager.diff", "false"),
    ("pager.show", "false"),
    ("pager.branch", "false"),
    ("pager.tag", "false"),
    ("diff.external", "/bin/false"),
    ("diff.ignoreSubmodules", "all"),
    ("submodule.recurse", "false"),
    ("status.submoduleSummary", "false"),
    ("log.showSignature", "false"),
    ("log.mailmap", "false"),
    ("core.attributesFile", "/dev/null"),
    ("core.commitGraph", "false"),
];

pub(crate) fn bind_read_configuration(command: &mut Command) {
    command.env("GIT_CONFIG_COUNT", SETTINGS.len().to_string());
    for (index, (key, value)) in SETTINGS.iter().enumerate() {
        command.env(format!("GIT_CONFIG_KEY_{index}"), key);
        command.env(format!("GIT_CONFIG_VALUE_{index}"), value);
    }
    command.env_remove("GIT_CONFIG_PARAMETERS");
    command.env("GIT_PAGER", "cat").env("PAGER", "cat").env("GIT_TERMINAL_PROMPT", "0");
    command.env("GIT_OPTIONAL_LOCKS", "0");
    command.env("GIT_GRAFT_FILE", "/dev/null");
    command.env("GIT_NOTES_REF", NOTES_REF_GIT_CANNOT_CREATE).env("GIT_NOTES_DISPLAY_REF", "");
}

const NOTES_REF_GIT_CANNOT_CREATE: &str = "refs/notes/resolute..shows-none";

const OPTIONS_THAT_SHOW_WHAT_THE_WORK_TREE_REWRITES: &[&str] = &["--notes", "--show-notes", "--standard-notes", "--use-mailmap", "--mailmap"];

const PLACEHOLDERS_THAT_READ_THE_MAILMAP: &[&str] = &["%aN", "%aE", "%aL", "%cN", "%cE", "%cL"];

pub(crate) fn shows_what_the_work_tree_can_rewrite(arg: &str) -> bool {
    OPTIONS_THAT_SHOW_WHAT_THE_WORK_TREE_REWRITES.iter().any(|option| arg.strip_prefix(option).is_some_and(|rest| rest.is_empty() || rest.starts_with('=')))
        || PLACEHOLDERS_THAT_READ_THE_MAILMAP.iter().any(|placeholder| arg.contains(placeholder))
}

fn read_subcommand_at(args: &[String]) -> Option<usize> {
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        match arg.as_str() {
            "--no-pager" | "-P" | "--no-optional-locks" => at += 1,
            "-C" | "--git-dir" | "--work-tree" | "--namespace" => { args.get(at + 1)?; at += 2; }
            "-c" => {
                if !super::classifier::a_git_setting_only_shapes_output(args.get(at + 1)?) { return None; }
                at += 2;
            }
            _ if arg.starts_with("-c") && !arg.starts_with("--") => {
                if !super::classifier::a_git_setting_only_shapes_output(&arg[2..]) { return None; }
                at += 1;
            }
            _ if arg.starts_with("-C") || ["--git-dir=", "--work-tree=", "--namespace="].iter().any(|prefix| arg.starts_with(prefix)) => at += 1,
            _ => return Some(at),
        }
    }
    None
}

pub(crate) fn bash_read_arguments(text: &str) -> Option<Vec<String>> {
    if text.len() > 65536 || text.contains(['$', '`', '\\', ';', '|', '&', '<', '>', '(', ')', '{', '}', '\n', '\r', '#']) { return None; }
    if !matches!(text.split_whitespace().next(), Some("git" | "/usr/bin/git" | "/bin/git")) { return None; }
    let args = super::catastrophic::literal_arguments(text)?;
    let subcommand_at = read_subcommand_at(&args)?;
    let subcommand = args[subcommand_at].as_str();
    if !matches!(subcommand, "status" | "log" | "diff" | "show" | "branch" | "tag" | "rev-parse") { return None; }
    let rest = &args[subcommand_at + 1..];
    if rest.iter().any(|arg| matches!(arg.as_str(), "--ext-diff" | "--textconv" | "--help" | "-h") || arg.starts_with("--output") || shows_what_the_work_tree_can_rewrite(arg)) { return None; }
    if subcommand == "branch" && crate::tools::inspect::writes_under_a_reading_command(subcommand, rest).is_some() { return None; }
    if subcommand == "tag" && !rest.is_empty() && (!matches!(rest[0].as_str(), "--list" | "-l") || rest.iter().any(|arg| arg.starts_with('-') && !matches!(arg.as_str(), "--list" | "-l"))) { return None; }
    Some(args)
}

pub(crate) fn read_command(arguments: &[String], cwd: &std::path::Path) -> Command {
    let mut command = Command::new("/usr/bin/git");
    command.arg("--no-pager");
    let subcommand_at = read_subcommand_at(arguments).expect("only parsed git reads are launched");
    command.args(&arguments[..=subcommand_at]);
    if matches!(arguments[subcommand_at].as_str(), "log" | "diff" | "show") { command.args(["--no-ext-diff", "--no-textconv"]); }
    command.args(&arguments[subcommand_at + 1..]).current_dir(cwd);
    bind_read_configuration(&mut command);
    command.env("GIT_ATTR_SOURCE", the_attribute_source_of_the_repository_read(&arguments[..subcommand_at], cwd));
    command
}

fn what_the_repository_answers(placing_options: &[String], cwd: &std::path::Path, asked: &[&str]) -> Option<String> {
    let mut probe = Command::new("/usr/bin/git");
    probe.args(placing_options).args(asked).current_dir(cwd);
    super::run::bounded_repository_config_inventory_compatible(probe).ok()
        .filter(|done| done.exit_code == Some(0) && !done.timed_out)
        .map(|done| String::from_utf8_lossy(&done.stdout).trim().to_string())
        .filter(|answer| !answer.is_empty())
}

fn the_attribute_source_of_the_repository_read(placing_options: &[String], cwd: &std::path::Path) -> String {
    what_the_repository_answers(placing_options, cwd, &["rev-parse", "-q", "--verify", "HEAD^{tree}"])
        .filter(|tree| tree.chars().all(|c| c.is_ascii_hexdigit()))
        .unwrap_or_else(|| the_empty_tree_of_the_repository_read(placing_options, cwd).to_string())
}

const EMPTY_TREES: &[(&str, &str)] = &[
    ("sha1", "4b825dc642cb6eb9a060e54bf8d69288fbee4904"),
    ("sha256", "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321"),
];

fn the_empty_tree_of_the_repository_read(placing_options: &[String], cwd: &std::path::Path) -> &'static str {
    let format = what_the_repository_answers(placing_options, cwd, &["rev-parse", "--show-object-format"]);
    EMPTY_TREES.iter().find(|(name, _)| format.as_deref() == Some(*name)).unwrap_or(&EMPTY_TREES[0]).1
}

pub(crate) fn without_read_helpers(mut confinement: super::run::Confinement) -> super::run::Confinement {
    confinement.seccomp = true;
    confinement.no_new_privs = true;
    confinement.deny_subprocess = true;
    confinement.deny_network = true;
    confinement.egress_bridge = false;
    confinement
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_diff_driver_added_after_preparation_cannot_start() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("git-read-driver-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let config = crate::config::from_str_for_test("sandbox = true\n[network]\negress_allowlist = []\n");
        let _config = crate::config::held::hold_for_this_session(&root, config);
        let git = |args: &[&str]| {
            let output = Command::new("/usr/bin/git").args(args).current_dir(&root).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
            assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
        };
        git(&["init", "--quiet"]);
        std::fs::write(root.join("tracked"), "before\n").unwrap();
        git(&["add", "tracked"]);
        let helper = root.join("driver");
        std::fs::write(&helper, "#!/bin/sh\nprintf ran > driver-ran\nprintf converted\n").unwrap();
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut prepared = Command::new("/usr/bin/git");
        prepared.args(["diff", "--no-ext-diff", "--textconv"]).current_dir(&root);
        git(&["config", "--local", "diff.late.textconv", helper.to_str().unwrap()]);
        std::fs::write(root.join(".gitattributes"), "tracked diff=late\n").unwrap();
        std::fs::write(root.join("tracked"), "after\n").unwrap();
        let output = super::super::run::bounded_git_read(prepared, std::time::Duration::from_secs(5), Default::default(), &crate::security::egress::Allowlist::nothing()).unwrap();
        eprintln!("git driver gate: exit={:?}, stderr={}", output.exit_code, String::from_utf8_lossy(&output.stderr));
        assert!(!output.timed_out);
        assert!(!root.join("driver-ran").exists(), "a late textconv driver ran");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_grafts_file_in_the_repository_does_not_rewrite_the_history_a_read_shows() {
        let root = crate::storage::scratch::root().join(format!("git-read-grafts-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("/usr/bin/git").args(["-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid"]).args(args).current_dir(&root).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
            assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8(output.stdout).unwrap()
        };
        git(&["init", "--quiet"]);
        git(&["commit", "--quiet", "--allow-empty", "-m", "first"]);
        git(&["commit", "--quiet", "--allow-empty", "-m", "second"]);
        let head = git(&["rev-parse", "HEAD"]);
        std::fs::create_dir_all(root.join(".git/info")).unwrap();
        std::fs::write(root.join(".git/info/grafts"), head.as_bytes()).unwrap();
        let shown = |pinned: bool| {
            let mut command = Command::new("/usr/bin/git");
            command.args(["log", "--format=%s"]).current_dir(&root).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null");
            if pinned { bind_read_configuration(&mut command); }
            String::from_utf8(command.output().unwrap().stdout).unwrap().lines().count()
        };
        let (unpinned, pinned) = (shown(false), shown(true));
        std::fs::remove_dir_all(&root).unwrap();
        if unpinned != 1 {
            crate::enforcement::stood_down("a grafts file under a pinned git read", Some(format!("this git does not honor .git/info/grafts ({unpinned} commits shown without the pin)").as_str()), "this row with a git that still reads grafts");
            return;
        }
        assert_eq!(pinned, 2, "a planted .git/info/grafts cut the history a pinned git read shows");
    }

    #[test]
    fn a_pinned_read_does_not_trust_the_repository_commit_graph() {
        let mut command = Command::new("/usr/bin/git");
        command.args(["config", "--get", "core.commitGraph"]).current_dir("/");
        bind_read_configuration(&mut command);
        let output = command.output().unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "false", "a pinned git read still uses the repository's commit-graph, which a write can forge");
    }

    #[test]
    fn a_mailmap_or_a_note_in_the_repository_does_not_change_the_history_a_read_shows() {
        let root = crate::storage::scratch::root().join(format!("git-read-mailmap-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("/usr/bin/git").args(["-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid"]).args(args).current_dir(&root).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
            assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
        };
        git(&["init", "--quiet"]);
        git(&["commit", "--quiet", "--allow-empty", "-m", "first"]);
        std::fs::write(root.join(".mailmap"), "Someone Else <else@example.invalid> fixture <fixture@example.invalid>\n").unwrap();
        git(&["notes", "add", "-m", "planted note", "HEAD"]);
        git(&["config", "notes.displayRef", "refs/notes/commits"]);
        let shown = |pinned: bool| {
            let mut command = Command::new("/usr/bin/git");
            command.args(["log"]).current_dir(&root).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null");
            if pinned { bind_read_configuration(&mut command); }
            let output = command.output().unwrap();
            format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
        };
        let (unpinned, pinned) = (shown(false), shown(true));
        std::fs::remove_dir_all(&root).unwrap();
        assert!(unpinned.contains("Someone Else") && unpinned.contains("planted note"), "the control failed: this git shows neither the mailmap nor the note unpinned: {unpinned}");
        assert!(pinned.contains("Author: fixture <fixture@example.invalid>") && !pinned.contains("Someone Else"), "an untracked .mailmap rewrote the author a pinned git read shows: {pinned}");
        assert!(!pinned.contains("planted note") && !pinned.contains("warning"), "a note under refs/notes showed under the commit in a pinned git read: {pinned}");
    }

    #[test]
    fn a_note_written_where_a_pinned_read_looks_is_not_shown() {
        let root = crate::storage::scratch::root().join(format!("git-read-planted-note-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("/usr/bin/git").args(["-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid"]).args(args).current_dir(&root).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
            assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        };
        git(&["init", "--quiet"]);
        git(&["commit", "--quiet", "--allow-empty", "-m", "first"]);
        git(&["notes", "--ref=resolute-shows-none", "add", "-m", "planted note", "HEAD"]);
        let planted = git(&["rev-parse", "refs/notes/resolute-shows-none"]);
        let head = git(&["rev-parse", "HEAD"]);
        let mut binding = Command::new("/usr/bin/git");
        bind_read_configuration(&mut binding);
        let pinned_ref = binding.get_envs().find(|(key, _)| *key == "GIT_NOTES_REF").and_then(|(_, value)| value).map(|value| value.to_string_lossy().into_owned()).unwrap_or_default();
        std::fs::create_dir_all(root.join(".git/refs/notes")).unwrap();
        std::fs::write(root.join(".git").join(&pinned_ref), format!("{planted}\n")).unwrap();
        let control = git(&["log", "--notes=resolute-shows-none"]);
        let shown: Vec<String> = [&["log"][..], &["show", "HEAD"][..], &["log", "--format=%H %N"][..]].iter().map(|args| {
            let mut command = Command::new("/usr/bin/git");
            command.args(*args).current_dir(&root).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null");
            bind_read_configuration(&mut command);
            let output = command.output().unwrap();
            format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
        }).collect();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(control.contains("planted note"), "the control failed: the planted note is not in the repository: {control}");
        assert!(shown.iter().take(2).all(|text| text.contains("first")) && shown.last().is_some_and(|text| text.contains(&head)) && shown.iter().all(|text| !text.contains("fatal") && !text.contains("warning")), "the control failed: a pinned read with the notes ref it uses did not run cleanly: {shown:?}");
        assert!(shown.iter().all(|text| !text.contains("planted note")), "a note written under the ref a pinned read uses showed under the commit: {shown:?}");
    }

    #[test]
    fn a_read_that_would_show_notes_or_mailmap_identities_is_not_taken_as_a_pinned_read() {
        let mut failed = Vec::new();
        for text in ["git log --notes=resolute-shows-none", "git show --show-notes=refs/notes/planted HEAD", "git log --standard-notes", "git log --notes", "git log --format=%aN", "git log --pretty=format:%cE", "git log --format=%aL", "git log --use-mailmap", "git show --mailmap HEAD"] {
            if bash_read_arguments(text).is_some() { failed.push(format!("`{text}` was taken as a pinned read")); }
        }
        for text in ["git log --format=%an%ae%cn%ce", "git log --no-notes", "git log --oneline", "git show HEAD"] {
            if bash_read_arguments(text).is_none() { failed.push(format!("the control `{text}` is no longer a pinned read")); }
        }
        assert!(failed.is_empty(), "{failed:#?}");
    }

    #[test]
    fn environment_configuration_outranks_repository_includes_and_is_inherited() {
        let root = crate::storage::scratch::root().join(format!("git-config-overrides-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join("included"), "[core]\nfsmonitor = ./repository-program\nhooksPath = ./hooks\n").unwrap();
        std::fs::write(root.join(".git/config"), format!("[include]\npath = {}\n", root.join("included").display())).unwrap();
        let mut command = Command::new("/usr/bin/git");
        command.args(["config", "--file", root.join(".git/config").to_str().unwrap(), "--includes", "--get", "core.fsmonitor"]);
        assert_eq!(command.output().unwrap().stdout, b"./repository-program\n");
        for (key, expected) in SETTINGS {
            let mut command = Command::new("/usr/bin/git");
            command.args(["-C", root.to_str().unwrap(), "config", "--get", key]);
            bind_read_configuration(&mut command);
            let output = command.output().unwrap();
            assert!(output.status.success(), "{key}: {}", String::from_utf8_lossy(&output.stderr));
            assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), *expected, "{key}");
        }
        let mut inherited = Command::new("/bin/sh");
        inherited.args(["-c", "exec /usr/bin/git config --get core.fsmonitor"]).current_dir(&root);
        bind_read_configuration(&mut inherited);
        assert_eq!(inherited.output().unwrap().stdout, b"false\n");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_work_tree_attribute_file_cannot_hide_a_change_from_a_pinned_diff() {
        let root = crate::storage::scratch::root().join(format!("git-read-attributes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut failed = Vec::new();
        for format in ["sha1", "sha256"] {
            let repository = root.join(format);
            std::fs::create_dir_all(&repository).unwrap();
            let git = |args: &[&str]| {
                let output = Command::new("/usr/bin/git").args(["-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid", "-c", "commit.gpgSign=false"]).args(args).current_dir(&repository).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
                assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
                String::from_utf8_lossy(&output.stdout).into_owned()
            };
            git(&["init", "--quiet", &format!("--object-format={format}")]);
            std::fs::write(repository.join("a.py"), "print(1)\n").unwrap();
            std::fs::write(repository.join("blob.bin"), [0u8, 1, 2, 0, 255, 0, 7]).unwrap();
            git(&["add", "a.py", "blob.bin"]);
            git(&["commit", "--quiet", "-m", "first"]);
            std::fs::write(repository.join("a.py"), "print(2)\n").unwrap();
            std::fs::write(repository.join("blob.bin"), [0u8, 9, 9, 0, 254, 0, 7]).unwrap();
            std::fs::write(repository.join(".gitattributes"), "*.py -diff\n").unwrap();
            let unpinned = git(&["-c", "core.attributesFile=/dev/null", "diff", "--no-ext-diff", "--no-textconv"]);
            if !unpinned.contains("Binary files a/a.py and b/a.py differ") {
                failed.push(format!("{format}: the control failed: the untracked attribute file did not hide the change from a plain git diff: {unpinned}"));
                continue;
            }
            for (arguments, cwd) in [(vec!["diff".to_string()], repository.clone()), (vec!["-C".to_string(), format.to_string(), "diff".to_string()], root.clone())] {
                let output = super::super::run::bounded_git_read(read_command(&arguments, &cwd), std::time::Duration::from_secs(20), Default::default(), &crate::security::egress::Allowlist::nothing()).unwrap();
                let shown = String::from_utf8_lossy(&output.stdout);
                if !shown.contains("+print(2)") {
                    failed.push(format!("{format} {arguments:?}: an untracked .gitattributes hid a code change from the pinned read: stdout {shown:?} stderr {:?}", String::from_utf8_lossy(&output.stderr)));
                }
                if !shown.contains("Binary files a/blob.bin and b/blob.bin differ") {
                    failed.push(format!("{format} {arguments:?}: a real binary change is no longer shown as binary: {shown:?}"));
                }
            }
        }
        let _ = std::fs::remove_dir_all(&root);
        assert!(failed.is_empty(), "{failed:#?}");
    }

    #[test]
    fn a_pinned_read_keeps_the_attributes_the_repository_committed() {
        let root = crate::storage::scratch::root().join(format!("git-read-committed-attributes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut failed = Vec::new();
        let pinned = |arguments: &[&str], cwd: &std::path::Path| {
            let arguments: Vec<String> = arguments.iter().map(|word| word.to_string()).collect();
            super::super::run::bounded_git_read(read_command(&arguments, cwd), std::time::Duration::from_secs(20), Default::default(), &crate::security::egress::Allowlist::nothing()).unwrap()
        };
        for format in ["sha1", "sha256"] {
            let repository = root.join(format);
            let unborn = root.join(format!("{format}-unborn"));
            std::fs::create_dir_all(&repository).unwrap();
            std::fs::create_dir_all(&unborn).unwrap();
            let git_in = |cwd: &std::path::Path, args: &[&str], attributes: Option<&str>| {
                let mut command = Command::new("/usr/bin/git");
                command.args(["-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid", "-c", "commit.gpgSign=false", "-c", "core.attributesFile=/dev/null"]).args(args).current_dir(cwd).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null");
                if let Some(source) = attributes { command.env("GIT_ATTR_SOURCE", source); }
                let output = command.output().unwrap();
                assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
                String::from_utf8_lossy(&output.stdout).into_owned()
            };
            let git = |args: &[&str]| git_in(&repository, args, None);
            git(&["init", "--quiet", &format!("--object-format={format}")]);
            std::fs::write(repository.join(".gitattributes"), "*.txt text eol=crlf\n").unwrap();
            std::fs::write(repository.join("a.txt"), "one\ntwo\n").unwrap();
            std::fs::write(repository.join("a.py"), "print(1)\n").unwrap();
            git(&["add", ".gitattributes", "a.txt", "a.py"]);
            git(&["commit", "--quiet", "-m", "first"]);
            std::fs::remove_file(repository.join("a.txt")).unwrap();
            git(&["checkout", "--", "a.txt"]);
            let long_ago = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_577_836_800);
            std::fs::File::options().write(true).open(repository.join("a.txt")).unwrap().set_modified(long_ago).unwrap();
            let empty = git(&["hash-object", "-t", "tree", "/dev/null"]);
            let unpinned = git_in(&repository, &["status", "--short"], Some(empty.trim()));
            if !unpinned.contains("a.txt") {
                failed.push(format!("{format}: the control failed: without the committed attributes the re-checked-out a.txt does not read as changed: {unpinned:?}"));
            }
            let status = pinned(&["status", "--short"], &repository);
            let shown = String::from_utf8_lossy(&status.stdout).into_owned();
            if shown.contains("a.txt") {
                failed.push(format!("{format}: a committed text/eol attribute was dropped, so an unchanged file reads as changed in a pinned status: {shown:?}"));
            }
            let diff = pinned(&["diff"], &repository);
            let shown = String::from_utf8_lossy(&diff.stdout).into_owned();
            if shown.contains("a.txt") {
                failed.push(format!("{format}: a committed text/eol attribute was dropped, so a pinned diff shows a whole unchanged file: {shown:?}"));
            }
            std::fs::write(repository.join(".gitattributes"), "*.txt text eol=crlf\n*.py -diff\n").unwrap();
            std::fs::write(repository.join("a.py"), "print(2)\n").unwrap();
            let diff = pinned(&["diff"], &repository);
            let shown = String::from_utf8_lossy(&diff.stdout).into_owned();
            if !shown.contains("+print(2)") {
                failed.push(format!("{format}: an edit to the tracked .gitattributes hid a code change from the pinned read: {shown:?}"));
            }
            git_in(&unborn, &["init", "--quiet", &format!("--object-format={format}")], None);
            std::fs::write(unborn.join("b.txt"), "new\n").unwrap();
            let status = pinned(&["status", "--short"], &unborn);
            let said = String::from_utf8_lossy(&status.stderr).into_owned();
            if status.exit_code != Some(0) || said.contains("attr-source") || !String::from_utf8_lossy(&status.stdout).contains("b.txt") {
                failed.push(format!("{format}: a pinned read in a repository with no commit failed: exit {:?} stderr {said:?}", status.exit_code));
            }
        }
        let _ = std::fs::remove_dir_all(&root);
        assert!(failed.is_empty(), "{failed:#?}");
    }
}
