#[path = "common/enforcement.rs"]
mod enforcement;
#[path = "common/processes.rs"]
mod processes;
#[path = "common/reads.rs"]
mod reads;
#[path = "common/release_key.rs"]
mod release_key;

use std::path::PathBuf;
use std::process::Command;

use resolute::install::optional;
use resolute::update::compat::{self, Store};
use resolute::update::{CheckResult, config_check};

fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(relative: &str) -> String {
    let path = crate_root().join(relative);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("{} should be readable: {err}", path.display()))
}

fn newer_than_this() -> String {
    format!("{}.0.0", resolute::update::Version::current().major + 1)
}

static ASKED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

struct Counted;

impl resolute::update::release::Source for Counted {
    fn read_text(&mut self, _: &str) -> Result<String, String> {
        ASKED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(newer_than_this())
    }
    fn read_bytes(&mut self, url: &str) -> Result<Vec<u8>, String> {
        panic!("the daemon's check downloaded {url}")
    }
}

fn counted() -> Box<dyn resolute::update::release::Source + Send> {
    Box::new(Counted)
}

#[test]
fn nothing_is_checked_unless_the_owner_chose_updates() {
    let home = resolute::storage::scratch::root().join(format!("update-chosen-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let layout = resolute::storage::Layout::at(home.clone());
    let log = resolute::daemon::log::DaemonLog::open(&home.join("daemon.log"), false).unwrap();
    let asking = resolute::daemon::updates::Asking { location: Some("https://releases.example".into()), source: counted };
    let told = std::sync::Mutex::new(Vec::<String>::new());
    let tell = |message: &resolute::daemon::protocol::ServerMessage| { if let resolute::daemon::protocol::ServerMessage::UpdateAvailable { version, .. } = message { told.lock().unwrap().push(version.clone()); } };
    let checking = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let settle = |checking: &std::sync::Arc<std::sync::atomic::AtomicBool>| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while checking.load(std::sync::atomic::Ordering::SeqCst) {
            assert!(std::time::Instant::now() < deadline, "the check did not finish");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    };
    let loaded = |text: &str| {
        std::fs::write(home.join("config.toml"), text).unwrap();
        resolute::config::load(&resolute::config::load::Paths {
            system_dir: home.join("system"), user_dir: home.clone(), project_dir: home.join("project").join(".resolute"),
        }).unwrap()
    };
    for text in ["", "[update]\nmode = \"off\"\n"] {
        let config = loaded(text);
        resolute::daemon::updates::check_and_act(&home, &layout, Some(&config), 1_000_000, &checking, &asking, &tell, &log);
        settle(&checking);
        assert_eq!(ASKED.load(std::sync::atomic::Ordering::SeqCst), 0, "the daemon asked for a release with updates {text:?}");
    }
    assert!(!resolute::daemon::updates::known_file(&home).exists(), "an unchosen or off update wrote what it knows");
    let prompted = loaded("[update]\nmode = \"prompted\"\n");
    resolute::daemon::updates::check_and_act(&home, &layout, Some(&prompted), 1_000_000, &checking, &asking, &tell, &log);
    settle(&checking);
    assert_eq!(ASKED.load(std::sync::atomic::Ordering::SeqCst), 1, "a prompted owner's daemon did not ask");
    resolute::daemon::updates::check_and_act(&home, &layout, Some(&prompted), 1_000_100, &checking, &asking, &tell, &log);
    resolute::daemon::updates::check_and_act(&home, &layout, Some(&prompted), 1_000_200, &checking, &asking, &tell, &log);
    settle(&checking);
    assert_eq!(ASKED.load(std::sync::atomic::Ordering::SeqCst), 1, "the daemon asked again within the day");
    assert_eq!(*told.lock().unwrap(), vec![newer_than_this()], "the pages were not told once");
    std::fs::remove_dir_all(home).unwrap();
}

#[test]
fn update_check_names_the_command_that_installs() {
    let result = CheckResult::Available { latest: "0.2.0".into(), current: "0.1.0".into() };
    assert_eq!(result.message(), "Version 0.2.0 is available (this is 0.1.0). `resolute update` installs it.");
}

#[test]
fn a_check_that_can_reach_nothing_is_never_a_silent_failure() {
    let said = resolute::update::check(&mut Counted, None, "0.1.0").message();
    assert!(
        said.contains("checks nowhere for updates"),
        "the operator is not told the check has nowhere to ask: {said}"
    );
    assert!(
        !said.to_lowercase().contains("try again"),
        "the operator is told to retry something that will answer the same way every \
         time: {said}"
    );
}

#[test]
fn the_binary_reports_update_status_without_touching_anything() {
    let binary = std::path::Path::new(env!("CARGO_BIN_EXE_resolute"));
    let out = Command::new(binary)
        .args(["update", "check"])
        .output()
        .expect("resolute should run");
    assert!(out.status.success());
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        said.contains("up to date") || said.contains("checks nowhere for updates"),
        "the command answered with neither of the two things it can truthfully say: \
         {said}"
    );
}

#[test]
fn the_install_script_refuses_to_update_a_running_daemon() {
    let script = read("install/install.sh");
    assert!(script.contains("Daemon is running. Stop it first"));
    assert!(script.contains("systemctl --user stop $unit.socket $unit.service"));
    for violent in ["kill -9", "kill -KILL", "pkill"] {
        assert!(!script.contains(violent), "{violent} is a forced kill");
    }
}

fn built_deb_scripts() -> Option<(String, String)> {
    let found = Command::new("sh")
        .args(["-c", "command -v dpkg-deb"])
        .output()
        .is_ok_and(|out| out.status.success());
    if !found {
        enforcement::may_stand_down(
            enforcement::REQUIRE_PACKAGES,
            "the maintainer scripts a built .deb carries",
            "dpkg-deb is not on this host, so no .deb can be built or read here",
            "this gate on a host with dpkg installed",
        );
        return None;
    }
    let root = resolute::storage::scratch::root()
        .join(format!("deb-scripts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("dist")).unwrap();
    let copied = Command::new("cp")
        .arg("-R")
        .arg(crate_root().join("packaging"))
        .arg(&root)
        .status()
        .unwrap();
    assert!(copied.success(), "the packaging directory could not be copied");
    for file in ["LICENSE", "THIRD-PARTY-LICENSES"] {
        std::fs::copy(crate_root().join(file), root.join(file)).unwrap();
    }
    std::fs::write(root.join("VERSION"), "9.9.9\n").unwrap();
    std::fs::write(
        root.join("dist/resolute-v9.9.9-x86_64-linux-musl"),
        "#!/bin/sh\nexit 0\n",
    )
    .unwrap();
    let checksummed = Command::new("sh")
        .arg("-c")
        .arg("sha256sum resolute-v9.9.9-x86_64-linux-musl > resolute-v9.9.9-x86_64-linux-musl.sha256")
        .current_dir(root.join("dist"))
        .status()
        .unwrap();
    assert!(checksummed.success(), "the build's checksum could not be written");
    let key = release_key::signed_by_a_test_key(&root.join("dist/resolute-v9.9.9-x86_64-linux-musl"), "staged");
    let built = Command::new("sh")
        .arg(root.join("packaging/build-deb.sh"))
        .arg("amd64")
        .env("RESOLUTE_MINISIGN_PUBKEY", &key)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "build-deb.sh did not build a package: {}",
        String::from_utf8_lossy(&built.stderr)
    );
    let deb = root.join("dist/resolute_9.9.9-1_amd64.deb");
    let read = |member: &str| {
        let out = Command::new("dpkg-deb")
            .arg("-I")
            .arg(&deb)
            .arg(member)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "the built package carries no {member}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    let scripts = (read("prerm"), read("preinst"));
    let _ = std::fs::remove_dir_all(&root);
    Some(scripts)
}

fn stops_every_daemon_gracefully(script: &str, name: &str) {
    let checked = Command::new("sh").args(["-n", "-c", script]).output().unwrap();
    assert!(
        checked.status.success(),
        "the {name} the package carries is not valid sh: {}",
        String::from_utf8_lossy(&checked.stderr)
    );
    assert!(
        script.contains("stop_every_daemon()"),
        "the {name} the package carries has no step that stops the daemons"
    );
    assert!(
        script.contains("/proc/[0-9]*") && script.contains("/usr/bin/resolute"),
        "the {name} does not look for every user's daemon, only one it can name"
    );
    assert!(
        script.contains("systemctl --user stop") && script.contains("kill -TERM"),
        "the {name} does not ask a daemon to stop the graceful way"
    );
    let runs: Vec<&str> = script
        .lines()
        .map(str::trim_start)
        .filter(|line| !line.starts_with("echo ") && !line.starts_with("printf "))
        .collect();
    assert!(runs.len() > 10, "the {name} was not read line by line: {runs:?}");
    for violent in ["kill -9", "kill -KILL", "SIGKILL", "pkill"] {
        assert!(
            !runs.iter().any(|line| line.contains(violent)),
            "the {name} runs {violent}, a forced kill"
        );
    }
    assert!(
        script.contains("The binary was not replaced") && script.contains("return 1"),
        "the {name} replaces the binary even when a daemon would not stop"
    );
}

#[test]
fn the_package_stops_the_daemon_before_the_binary_is_replaced() {
    let Some((prerm, preinst)) = built_deb_scripts() else {
        return;
    };
    stops_every_daemon_gracefully(&prerm, "prerm");
    stops_every_daemon_gracefully(&preinst, "preinst");
    let prerm_upgrade = prerm
        .split_once("case \"$1\" in")
        .map(|(_, cases)| cases)
        .expect("the prerm does not look at why it was called");
    assert!(
        prerm_upgrade.contains("upgrade)") && prerm_upgrade.contains("remove|deconfigure)"),
        "the prerm does not stop the daemons on both upgrade and removal"
    );
    assert!(
        prerm_upgrade.matches("stop_every_daemon").count() >= 2,
        "the prerm names the cases and stops the daemons in only one of them"
    );
    let preinst_upgrade = preinst
        .split_once("case \"$1\" in")
        .map(|(_, cases)| cases)
        .expect("the preinst does not look at why it was called");
    assert!(
        preinst_upgrade.contains("upgrade)") && preinst_upgrade.contains("stop_every_daemon"),
        "the preinst does not stop the daemons on an upgrade, so an upgrade from a \
         package whose prerm could not stop them replaces the binary under them"
    );
}

#[test]
fn the_package_never_removes_operator_data() {
    let script = read("packaging/build-deb.sh");
    assert!(script.contains("preserved and are not removed"));
    assert!(!script.contains("rm -rf ~/.resolute"));
    assert!(!script.contains("rm -rf $HOME/.resolute"));
}

#[test]
fn the_script_rerun_preserves_config_and_restarts_only_an_enabled_service() {
    let script = read("install/install.sh");
    assert!(script.contains("restart_if_enabled"));
    assert!(script.contains("is-enabled"));
    assert!(script.contains("are unchanged"));
}

#[test]
fn an_existing_unit_file_is_backed_up_before_replacement() {
    let module = read("src/setup/systemd.rs");
    assert!(module.contains("Backing up old systemd unit"));
    assert!(module.contains("Replacing with new unit"));
}

#[test]
fn a_newer_data_format_refuses_startup() {
    assert!(compat::gate(Store::SessionLog, 2, 1).is_err());
    assert!(compat::gate(Store::PromptLibrary, 3, 2).is_err());
}

#[test]
fn the_refusal_messages_are_the_declared_sentences() {
    assert_eq!(
        compat::gate(Store::SessionLog, 2, 1).unwrap_err(),
        "Session log format v2 is newer than this binary supports (v1). The operator must update \
         Resolute to read these sessions."
    );
    assert_eq!(
        compat::gate(Store::PromptLibrary, 3, 2).unwrap_err(),
        "Prompt library schema v3 is newer than this binary supports (v2). The operator must update \
         Resolute."
    );
}

#[test]
fn a_format_this_binary_does_not_support_is_refused() {
    assert!(compat::gate(Store::PromptLibrary, 1, 2).unwrap_err().contains("move"));
}

#[test]
fn the_data_format_only_moves_forward() {
    for store in [Store::SessionLog, Store::PromptLibrary] {
        for found in 2..12u32 {
            assert!(compat::gate(store, found, 1).is_err(), "{store:?} v{found}");
        }
    }
}

#[test]
fn config_check_changes_nothing_on_its_own() {
    let doc: toml_edit::DocumentMut = "default_mode = \"deep-reasoning\"\n".parse().unwrap();
    let before = doc.to_string();
    let _ = config_check::inspect(&doc);
    assert_eq!(doc.to_string(), before);
}

#[test]
fn a_config_that_omits_every_key_is_valid() {
    let doc: toml_edit::DocumentMut = "".parse().unwrap();
    assert!(config_check::inspect(&doc).is_empty());
}

#[test]
fn an_unrecognized_key_is_nothing_the_migration_walk_answers() {
    let doc: toml_edit::DocumentMut = "future_key = 1\n".parse().unwrap();
    assert!(
        config_check::inspect(&doc).is_empty(),
        "the migration walk answers for a key it cannot migrate, so the loader's \
         account of that key is not the only one an operator reads"
    );
}

#[test]
fn the_dependency_installer_exists_and_is_posix_sh() {
    let path = crate_root().join("install/deps.sh");
    assert!(path.exists(), "an optional dependency needs an installer");
    assert!(read("install/deps.sh").starts_with("#!/bin/sh"));

    let checked = Command::new("sh").arg("-n").arg(&path).output().unwrap();
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
}

#[test]
fn the_installer_detects_the_declared_package_managers() {
    let script = read("install/deps.sh");
    for manager in ["apt-get", "dnf", "pacman", "zypper"] {
        assert!(script.contains(manager), "{manager} should be detected");
    }
    assert!(script.contains("Unsupported package manager"));
}

#[test]
fn the_installer_verifies_each_dependency_after_installing_it() {
    let script = read("install/deps.sh");
    assert!(script.contains("command -v \"$program\""));
    assert!(script.contains("Summary"));
}

#[test]
fn the_installer_handles_privileges_the_declared_way() {
    let script = read("install/deps.sh");
    assert!(script.contains("id -u"));
    assert!(script.contains("command -v sudo"));
    assert!(script.contains("Re-run this script as root."));
}

#[test]
fn the_installer_does_not_install_an_http_client() {
    let script = read("install/deps.sh");
    for absent in [
        "install curl",
        "install wget",
        "$INSTALL curl",
        "$INSTALL wget",
    ] {
        assert!(
            !script.contains(absent),
            "{absent} is not an optional dependency"
        );
    }
}

#[test]
fn the_installer_does_not_install_an_editor() {
    let script = read("install/deps.sh");
    for editor in [
        "install vim",
        "install nano",
        "install emacs",
        "$INSTALL vim",
    ] {
        assert!(
            !script.contains(editor),
            "{editor} is a user preference, not ours to install"
        );
    }
    assert!(script.contains("$EDITOR is not set"));
}

#[test]
fn the_dependency_table_carries_the_declared_messages_verbatim() {
    let messages: Vec<&str> = optional::DEPENDENCIES.iter().map(|d| d.message).collect();
    assert!(messages.contains(
        &"Git tool unavailable: git was not found on the host PATH. Neither is `git` under Bash - \
          the operator checks the installation and PATH."
    ));
    assert!(messages
        .contains(&"Orchestrate tool unavailable: neither docker nor podman was found on the host PATH."));
    assert!(messages.contains(
        &"Notebook: jupyter was not found on the host PATH, so `execute` is unavailable. Read and \
          edit work."
    ));
}

#[test]
fn every_optional_dependency_names_a_program_its_own_tool_may_spawn() {
    for dep in optional::DEPENDENCIES {
        let permissions = resolute::sandbox::manifest::native(dep.tool).unwrap_or_else(|| {
            panic!(
                "{} is an optional dependency of a tool with no permission manifest",
                dep.tool
            )
        });
        let spawnable = dep
            .programs
            .iter()
            .any(|program| permissions.exec.may_exec(program));
        assert!(
            spawnable,
            "the {} tool declares {:?} as an optional dependency and its permission manifest \
             admits none of them, so it can never spawn one and installing one changes nothing: \
             {}",
            dep.tool,
            dep.programs,
            permissions.exec.describe()
        );
    }
}

#[test]
fn no_optional_dependency_is_required_for_core_operation() {
    let absent = optional::Dependency {
        tool: "Absent",
        programs: &["definitely-not-installed-xyzzy"],
        message: "Absent tool unavailable.",
        install: "operator installs the fixture",
    };
    assert!(!absent.satisfied());
    assert_eq!(absent.status_message(), Some("Absent tool unavailable."));

    for dep in optional::DEPENDENCIES {
        assert_eq!(
            dep.status_message().is_none(),
            dep.satisfied(),
            "{}",
            dep.tool
        );
    }
    let _ = optional::missing();
}

#[test]
fn the_editor_fallback_stops_after_vi() {
    assert_eq!(
        optional::NO_EDITOR,
        "No editor available. Set $EDITOR to write a prompt in one."
    );

    match optional::editor() {
        Some(chosen) => {
            let from_env = std::env::var("EDITOR").unwrap_or_default();
            assert!(
                chosen == from_env || chosen == "vi",
                "editor() returned '{chosen}', which is neither $EDITOR nor vi"
            );
        }
        None => assert!(
            !optional::on_path("vi"),
            "vi exists, so it should have been chosen"
        ),
    }
}

#[test]
fn the_docs_publish_the_dependency_script_at_the_path_it_lives_at() {
    let doc = read("docs/install.md");
    for path in [
        "crates/resolute/install/deps.sh",
        "crates/resolute/install/install.sh",
    ] {
        assert!(
            doc.contains(path),
            "the installation guide does not name `{path}`, which is where the script is"
        );
        assert!(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .and_then(std::path::Path::parent)
                .map(|root| root.join(path))
                .is_some_and(|full| full.is_file()),
            "the installation guide sends a reader to `{path}` and nothing is there"
        );
    }

    let script = read("install/deps.sh");
    for program in ["git", "git-lfs", "jupyter"] {
        assert!(
            doc.contains(program) && script.contains(program),
            "`{program}` is installed by the script and the guide does not name it"
        );
    }
    let installs: Vec<&str> = script
        .lines()
        .filter_map(|line| line.trim().strip_prefix("install_one "))
        .filter_map(|rest| rest.split_whitespace().next())
        .collect();
    assert_eq!(
        installs,
        vec!["git", "git-lfs", "jupyter"],
        "the guide says the script installs git, git-lfs and jupyter and it installs {installs:?}"
    );
}

#[test]
fn the_installers_own_words_are_the_ones_the_guide_quotes() {
    let doc = read("docs/install.md");
    let script = read("install/install.sh");
    let quoted: String = doc
        .lines()
        .skip_while(|l| !l.starts_with("> Namespaces unavailable"))
        .take_while(|l| l.starts_with('>'))
        .map(|l| l.trim_start_matches('>').trim())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        !quoted.is_empty(),
        "the guide no longer quotes the sandbox warning"
    );
    assert!(
        script.contains(&quoted.replace('`', "\\`")),
        "the guide quotes a sandbox warning the installer does not print (the script escapes \
         each backtick, which the shell prints as a backtick):\n{quoted}"
    );
    assert!(
        script.contains("minisign") && doc.contains("`minisign` is required"),
        "the installer needs minisign and the guide does not say so"
    );
    let flat = doc.lines().map(str::trim_end).collect::<Vec<_>>().join(" ");
    assert!(
        script.contains("the installer does not install without it")
            && flat.contains("stops before it"),
        "the installer and the guide do not both say that a host with no sha256sum \
         or shasum gets no install"
    );
    assert!(
        !script.contains("skipping the checksum check"),
        "the installer still skips the checksum check on a host that cannot compute one"
    );
    let empty = resolute::storage::scratch::root()
        .join(format!("no-checksum-tool-{}", std::process::id()));
    std::fs::create_dir_all(&empty).unwrap();
    let ran = Command::new("/bin/sh")
        .arg("-c")
        .arg(". \"$1\"; need_checksum_tool; echo INSTALLED_ANYWAY")
        .arg("sh")
        .arg(crate_root().join("install/install.sh"))
        .env_clear()
        .env("PATH", &empty)
        .env("HOME", &empty)
        .env("RESOLUTE_INSTALL_SOURCED", "1")
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&empty);
    let said = String::from_utf8_lossy(&ran.stderr).to_string();
    assert!(
        !ran.status.success()
            && !String::from_utf8_lossy(&ran.stdout).contains("INSTALLED_ANYWAY")
            && said.contains("the installer does not install without it"),
        "on a host with neither sha256sum nor shasum the installer went on: exit {:?}, {said}",
        ran.status.code()
    );
}

#[test]
fn every_way_a_daemon_is_run_is_one_the_package_stops() {
    let dir = resolute::storage::scratch::root().join(format!("stop-daemons-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let script = crate_root().join("packaging/stop-daemons.sh");
    let runs = |argv: &[&str]| -> bool {
        let cmdline = dir.join("cmdline");
        let mut body = argv.join("\0");
        body.push('\0');
        std::fs::write(&cmdline, body).expect("a command line");
        std::process::Command::new("sh")
            .arg("-c")
            .arg(format!(". '{}'; runs_the_daemon '{}'", script.display(), cmdline.display()))
            .status()
            .expect("sh runs")
            .success()
    };
    let serving: &[&[&str]] = &[
        &["/usr/bin/resolute", "daemon", "start"],
        &["/usr/bin/resolute", "daemon", "restart"],
        &["resolute", "-q", "daemon", "start"],
    ];
    let not_serving: &[&[&str]] = &[
        &["/usr/bin/resolute", "daemon", "status"],
        &["/usr/bin/resolute", "daemon", "stop"],
        &["/usr/bin/resolute", "run", "daemon", "start-up notes"],
        &["/usr/bin/resolute", "ask", "start"],
    ];
    let missed: Vec<String> = serving.iter().filter(|argv| !runs(argv)).map(|argv| argv.join(" ")).collect();
    let taken: Vec<String> = not_serving.iter().filter(|argv| runs(argv)).map(|argv| argv.join(" ")).collect();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        missed.is_empty(),
        "a daemon serving from /usr/bin/resolute is not one the package stops before it replaces the binary under it: {missed:?}"
    );
    assert!(taken.is_empty(), "the control failed: a command that runs no daemon is one the package would stop: {taken:?}");
}

#[test]
fn an_rpm_scriptlet_whose_daemon_would_not_stop_fails_so_the_binary_is_not_replaced() {
    let script = read("packaging/build-rpm.sh");
    let scriptlet = |section: &str| -> String {
        let (_, after) = script
            .split_once(&format!("printf '%%{section}\\n'"))
            .unwrap_or_else(|| panic!("build-rpm.sh writes no %{section} scriptlet"));
        let (_, body) = after.split_once("cat <<'EOF'\n").expect("the scriptlet body");
        body.split_once("\n%changelog").map_or(body, |(kept, _)| kept).split("\nEOF\n").next().unwrap_or_default().to_string()
    };
    for (section, argument) in [("pre", "2"), ("preun", "0")] {
        let body = scriptlet(section);
        let run = |stops: bool| {
            let stub = match stops {
                true => "stop_every_daemon() { STOPPED=yes; return 0; }",
                false => "stop_every_daemon() { STOPPED=\"\"; echo 'The binary was not replaced.' >&2; return 1; }",
            };
            std::process::Command::new("sh")
                .arg("-c")
                .arg(format!("{stub}\n{body}"))
                .arg("scriptlet")
                .arg(argument)
                .status()
                .expect("sh runs")
                .success()
        };
        assert!(
            !run(false),
            "the %{section} scriptlet said the binary was not replaced and exited 0, so rpm went on and replaced it under a running daemon:\n{body}"
        );
        assert!(run(true), "the control failed: the %{section} scriptlet fails when every daemon stopped:\n{body}");
    }
}

#[test]
fn the_dependency_script_exits_non_zero_and_names_what_failed() {
    use std::os::unix::fs::PermissionsExt;
    let run = |tag: &str, installs: bool| -> (bool, String) {
        let bin = resolute::storage::scratch::root().join(format!("deps-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&bin);
        std::fs::create_dir_all(&bin).expect("a bin directory");
        for tool in ["sh", "tail", "awk", "cut", "id", "cat", "printf", "chmod"] {
            if let Some(found) = ["/usr/bin", "/bin"].iter().map(|dir| std::path::Path::new(dir).join(tool)).find(|path| path.exists()) {
                std::os::unix::fs::symlink(found, bin.join(tool)).expect("a tool link");
            }
        }
        let script = |name: &str, body: String| {
            let path = bin.join(name);
            std::fs::write(&path, body).expect("a stand-in");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("executable");
        };
        script("sudo", "#!/bin/sh\n\"$@\"\n".to_string());
        let apt = match installs {
            true => format!(
                "#!/bin/sh\nfor p in git git-lfs jupyter; do printf '#!/bin/sh\\ncase \"$1\" in kernelspec) echo \"  python3    /k\" ;; esac\\necho \"$p version 2.40.0\"\\n' > '{0}'/$p; chmod 755 '{0}'/$p; done\nexit 0\n",
                bin.display()
            ),
            false => "#!/bin/sh\necho 'E: Unable to locate package' >&2\nexit 100\n".to_string(),
        };
        script("apt-get", apt);
        let out = std::process::Command::new(bin.join("sh"))
            .arg(crate_root().join("install/deps.sh"))
            .env_clear()
            .env("PATH", &bin)
            .env("EDITOR", "vi")
            .output()
            .expect("deps.sh runs");
        let _ = std::fs::remove_dir_all(&bin);
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    };
    let (ok, said) = run("failing", false);
    assert!(!ok, "deps.sh exited 0 after git, git-lfs and jupyter failed to install:\n{said}");
    assert!(said.contains("complete, with failures: git git-lfs jupyter."), "{said}");
    let (ok, said) = run("installing", true);
    assert!(ok, "the control failed: an install where everything landed exited non-zero:\n{said}");
    assert!(said.contains("Dependency installation complete.") && !said.contains("with failures"), "{said}");
}

#[test]
fn a_deb_is_built_only_for_a_debian_architecture_and_the_musl_build() {
    for refused in ["x86_64", "aarch64", "x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu", "i386"] {
        let out = std::process::Command::new("sh")
            .arg(crate_root().join("packaging/build-deb.sh"))
            .arg(refused)
            .output()
            .expect("build-deb.sh runs");
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "build-deb.sh accepted `{refused}`, which is not a Debian architecture or not the musl build: {said}");
        assert!(said.contains("must be amd64 or arm64") && said.contains(refused), "`{refused}` was refused for another reason: {said}");
    }
    for accepted in ["amd64", "arm64"] {
        let control = std::process::Command::new("sh")
            .arg(crate_root().join("packaging/build-deb.sh"))
            .arg(accepted)
            .output()
            .expect("build-deb.sh runs");
        let said = String::from_utf8_lossy(&control.stderr);
        assert!(
            !said.contains("must be amd64 or arm64") && (said.contains("does not exist") || said.contains("dpkg-deb not found") || control.status.success()),
            "the control failed: `{accepted}` did not get past the architecture check: {said}"
        );
    }
}

#[test]
fn an_rpm_is_built_only_for_an_rpm_architecture_and_the_musl_build() {
    for refused in ["amd64", "arm64", "x86_64-unknown-linux-gnu", "aarch64-unknown-linux-musl", "i386"] {
        let out = std::process::Command::new("sh")
            .arg(crate_root().join("packaging/build-rpm.sh"))
            .arg(refused)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("build-rpm.sh runs");
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "build-rpm.sh accepted `{refused}`, which is not an RPM architecture or not the musl build: {said}");
        assert!(said.contains("must be x86_64 or aarch64") && said.contains(refused), "`{refused}` was refused for another reason: {said}");
    }
    for accepted in ["x86_64", "aarch64"] {
        let control = std::process::Command::new("sh")
            .arg(crate_root().join("packaging/build-rpm.sh"))
            .arg(accepted)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("build-rpm.sh runs");
        let said = String::from_utf8_lossy(&control.stderr);
        assert!(
            !said.contains("must be x86_64 or aarch64") && (said.contains("does not exist") || said.contains("rpmbuild not found") || control.status.success()),
            "the control failed: `{accepted}` did not get past the architecture check: {said}"
        );
    }
}

fn quoted_commands(said: &str) -> Vec<String> {
    said.split('\'')
        .skip(1)
        .step_by(2)
        .filter(|part| part.starts_with("resolute ") || part.starts_with("systemctl ") || part.starts_with("kill "))
        .map(str::to_string)
        .collect()
}

#[test]
fn every_command_the_installer_names_for_a_running_daemon_lets_it_install() {
    let dir = resolute::storage::scratch::root().join(format!("installer-daemon-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let home = dir.join("home");
    std::fs::create_dir_all(dir.join("bin")).expect("a scratch directory");
    std::fs::create_dir_all(&home).expect("a home");
    std::fs::write(home.join("config.toml"), "[dashboard]\nenabled = false\n").expect("a config");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_resolute"), dir.join("bin/resolute")).expect("resolute on the path");
    let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap_or_default());
    let installer = crate_root().join("install/install.sh");
    let refuse = || {
        Command::new("sh")
            .arg("-c")
            .arg(format!("RESOLUTE_INSTALL_SOURCED=1 . '{}'\nrefuse_if_daemon_running\n", installer.display()))
            .env("PATH", &path)
            .env("RESOLUTE_HOME", &home)
            .output()
            .expect("sh runs")
    };
    let start = || {
        let mut daemon = processes::Owned::adopt(
            Command::new(env!("CARGO_BIN_EXE_resolute"))
                .args(["daemon", "start"])
                .env("RESOLUTE_HOME", &home)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("the daemon starts"),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !home.join("resolute.pid").exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let _ = daemon.try_wait();
        daemon
    };

    let daemon = start();
    let first = refuse();
    let said = String::from_utf8_lossy(&first.stderr).to_string();
    drop(daemon);
    let named = quoted_commands(&said);
    assert!(!first.status.success() && !named.is_empty(), "the control failed: a running daemon was not refused, or nothing was named: {said}");
    let mut failed = Vec::new();
    for command in &named {
        let mut daemon = start();
        let _ = Command::new("sh").arg("-c").arg(command).env("PATH", &path).env("RESOLUTE_HOME", &home).output();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while daemon.try_wait().ok().flatten().is_none() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        if !refuse().status.success() {
            failed.push(command.clone());
        }
        drop(daemon);
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(failed.is_empty(), "the installer named {failed:?}, and after following it the next run refuses again: {said}");
}

#[test]
fn the_installer_stops_and_restarts_the_unit_named_for_the_data_root() {
    let dir = resolute::storage::scratch::root().join(format!("installer-unit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let account = dir.join("account");
    let second = dir.join("second home");
    let bin = dir.join("bin");
    for made in [&account, &second, &bin] {
        std::fs::create_dir_all(made).expect("a scratch directory");
    }
    let installer = crate_root().join("install/install.sh");
    let calls = dir.join("calls");
    let service = dir.join("resolute.service");
    let executable = std::fs::canonicalize(env!("CARGO_BIN_EXE_resolute")).unwrap();
    std::os::unix::fs::symlink(&executable, bin.join("resolute")).unwrap();
    std::fs::write(&service, format!("[Service]\nExecStart={} daemon start\nRestrictSUIDSGID=true\n", executable.display())).unwrap();
    let run = |home: Option<&std::path::Path>, unit: &str, step: &str| {
        let stub = bin.join("systemctl");
        std::fs::write(
            &stub,
            format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\ncase \"$*\" in\n  \"--user is-active --quiet {unit}.service\") exit 0 ;;\n  \"--user is-enabled {unit}.socket\") exit 0 ;;\n  \"--user restart {unit}.service\") exit 0 ;;\n  *list-unit-files*) echo \"{unit}.service enabled\" ;;\n  *FragmentPath*) echo \"{}\" ;;\n  *is-active*|*is-enabled*) exit 3 ;;\n  *restart*) echo \"Unit $3 not found.\" >&2; exit 5 ;;\nesac\nexit 0\n",
                calls.display(), service.display()
            ),
        )
        .expect("a systemctl stand-in");
        let mut mode = std::fs::metadata(&stub).expect("metadata").permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut mode, 0o755);
        std::fs::set_permissions(&stub, mode).expect("executable");
        let _ = std::fs::remove_file(&calls);
        let mut command = Command::new("sh");
        command
            .arg("-c")
            .arg(format!("RESOLUTE_INSTALL_SOURCED=1 . '{}'\n{step}\n", installer.display()))
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("HOME", &account)
            .env("RESOLUTE_INSTALL_DIR", &bin)
            .env_remove("RESOLUTE_HOME")
            .stdin(std::process::Stdio::null());
        if let Some(home) = home {
            command.env("RESOLUTE_HOME", home);
        }
        let out = command.output().expect("sh runs");
        (String::from_utf8_lossy(&out.stderr).to_string(), reads::absent_or_read(&calls))
    };
    let mut said = Vec::new();
    for (home, root) in [(None, account.join(".resolute")), (Some(second.as_path()), second.clone())] {
        std::fs::create_dir_all(&root).expect("a data root");
        std::fs::write(root.join("config.toml"), "[dashboard]\nenabled = false\n").expect("a config");
        let daemon = processes::Owned::adopt(
            Command::new(env!("CARGO_BIN_EXE_resolute"))
                .args(["daemon", "start"])
                .env("HOME", &account)
                .env("RESOLUTE_HOME", &root)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("the daemon starts"),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !root.join("resolute.pid").exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(root.join("resolute.pid").exists(), "the control failed: the daemon on {} wrote no pid file", root.display());
        let unit = match home {
            None => "resolute".to_string(),
            Some(_) => resolute::setup::systemd::unit_name_for(&resolute::storage::Layout::at(&root)),
        };
        let (refused, _) = run(home, &unit, "refuse_if_daemon_running");
        let (restarted, restart_calls) = run(home, &unit, "restart_if_enabled");
        drop(daemon);
        said.push((unit, refused, restarted, restart_calls));
    }
    let _ = std::fs::remove_dir_all(&dir);
    let (_, default_refused, _, default_calls) = &said[0];
    assert!(
        default_refused.contains("systemctl --user stop resolute.socket resolute.service") && default_calls.contains("restart resolute.service"),
        "the control failed: the default data root's unit was not named or restarted: {default_refused} {default_calls}"
    );
    let (unit, refused, restarted, calls_made) = &said[1];
    assert!(unit.starts_with("resolute-") && unit.len() == "resolute-".len() + 8, "the control failed: a second data root is not served by a unit of its own: {unit}");
    assert!(
        refused.contains(&format!("systemctl --user stop {unit}.socket {unit}.service")),
        "with RESOLUTE_HOME set to a second data root, the installer's refusal does not name that root's unit {unit}: {refused}"
    );
    assert!(
        calls_made.contains(&format!("restart {unit}.service")) && !restarted.contains("Could not restart"),
        "with RESOLUTE_HOME set to a second data root, the installer did not restart that root's unit {unit}: {restarted} {calls_made}"
    );
}

#[test]
fn the_install_guide_runs_the_release_scripts_with_what_they_require() {
    let guide = reads::must_read(&crate_root().join("docs/install.md"));
    let block = guide.split("## Building the release artifacts").nth(1).expect("the maintainers' section").split("```").nth(1).expect("its command block");
    for script in ["ops/build-release.sh", "ops/sign-release.sh"] {
        let source = reads::must_read(&crate_root().join(script));
        assert!(
            source.contains("RELEASES_ON_GITHUB=\"https://github.com/Freedom-LLM/Resolute/releases\"")
                && source.contains("${RESOLUTE_RELEASE_BASE_URL:-$RELEASES_ON_GITHUB}"),
            "{script} no longer falls back to the release location when RESOLUTE_RELEASE_BASE_URL is unset, so install.md, which runs it without one, runs it into a refusal"
        );
    }
    for (script, needs) in [
        ("ops/build-release.sh", &["RESOLUTE_MINISIGN_PUBKEY"][..]),
        ("ops/sign-release.sh", &[][..]),
    ] {
        let source = reads::must_read(&crate_root().join(script));
        for variable in needs {
            assert!(source.contains(&format!("${{{variable}:-}}")), "the control failed: {script} no longer reads {variable}");
        }
        let mut set: Vec<&str> = Vec::new();
        let mut runs = 0;
        for line in block.lines() {
            let command = line.split('#').next().unwrap_or_default();
            if command.trim_start().starts_with("export ") {
                set.extend(needs.iter().copied().filter(|variable| command.contains(&format!("{variable}="))));
            }
            if command.contains(script) {
                runs += 1;
                for variable in needs {
                    assert!(
                        set.contains(variable) || command.contains(&format!("{variable}=")),
                        "install.md runs {script} without {variable}, which it refuses to run without: {line}"
                    );
                }
            }
        }
        assert!(runs >= 1, "install.md's maintainers' commands no longer run {script}, so nothing here was checked");
    }
}

#[test]
fn the_rpm_the_install_guide_names_is_the_file_rpmbuild_writes() {
    let packager = reads::must_read(&crate_root().join("packaging/build-rpm.sh"));
    let release = packager.lines().find_map(|line| line.strip_prefix("Release:")).expect("build-rpm.sh names the release of its package").trim().to_string();
    let written = format!("resolute-<version>-{}.x86_64.rpm", release.replace("%{?dist}", ".fc40"));
    assert!(release.contains("%{?dist}"), "the control failed: build-rpm.sh no longer names a dist release ({release}), so the file name checked here is not the one rpmbuild writes");
    let guide = reads::must_read(&crate_root().join("docs/install.md"));
    let named = regex::Regex::new(r"resolute-<version>-[^ ]*\.rpm").expect("a pattern").find(&guide).expect("the install guide names an rpm").as_str().to_string();
    let glob = format!("^{}$", regex::escape(&named).replace(r"\*", ".*"));
    assert!(
        regex::Regex::new(&glob).expect("a glob").is_match(&written),
        "the install guide names {named}, and on a Fedora host rpmbuild writes {written} (Release: {release})"
    );
}

#[test]
fn the_installer_suggests_a_glibc_build_only_with_the_release_that_publishes_one() {
    let installer = reads::must_read(&crate_root().join("install/install.sh"));
    let document = reads::must_read(&crate_root().join("docs/install.md"));
    for (named, text) in [("install/install.sh", &installer), ("docs/install.md", &document)] {
        let offers: Vec<&str> = text.lines().filter(|line| line.contains("RESOLUTE_LIBC=gnu") || line.contains("| `RESOLUTE_LIBC`")).collect();
        assert!(!offers.is_empty(), "the control failed: {named} no longer has a line offering the glibc build, so nothing here was checked");
        for line in offers {
            assert!(
                line.contains("--with-glibc"),
                "{named} offers the glibc build without saying only a release built with --with-glibc publishes one: {line}"
            );
        }
    }
    let dir = resolute::storage::scratch::root().join(format!("installer-gnu-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bin")).expect("a scratch directory");
    std::fs::write(dir.join("bin/curl"), "#!/bin/sh\necho 'curl: (22) The requested URL returned error: 404' >&2\nexit 22\n").expect("a curl stand-in");
    let mut mode = std::fs::metadata(dir.join("bin/curl")).expect("metadata").permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut mode, 0o755);
    std::fs::set_permissions(dir.join("bin/curl"), mode).expect("executable");
    let fetched_for = |arch: &str, libc: &str| {
        let out = Command::new("sh")
            .arg("-c")
            .arg(format!("RESOLUTE_INSTALL_SOURCED=1 . '{}'\nLIBC={libc}\narch={arch}\nfetch_the_build https://release.example.com/download/v9.9.9/resolute-v9.9.9-{arch}-linux-{libc} '{}'\n", crate_root().join("install/install.sh").display(), dir.join("out").display()))
            .env("PATH", format!("{}:/usr/bin:/bin", dir.join("bin").display()))
            .stdin(std::process::Stdio::null())
            .output()
            .expect("sh runs");
        (out.status.success(), String::from_utf8_lossy(&out.stderr).to_string())
    };
    let fetched = |libc: &str| fetched_for("x86_64", libc);
    let (musl_ok, musl_said) = fetched("musl");
    let (gnu_ok, gnu_said) = fetched("gnu");
    let (arm_ok, arm_said) = fetched_for("aarch64", "musl");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!musl_ok && musl_said.contains("Download failed") && !musl_said.contains("glibc"), "the control failed: {musl_said}");
    assert!(
        !gnu_ok && gnu_said.contains("Download failed") && gnu_said.contains("--with-glibc") && gnu_said.contains("RESOLUTE_LIBC"),
        "a glibc download that failed does not say the release may publish no glibc build: {gnu_said}"
    );
    assert!(!musl_said.contains("ARM64"), "the control failed: an x86-64 download that failed speaks of ARM64: {musl_said}");
    assert!(
        !arm_ok && arm_said.contains("Download failed") && arm_said.contains("ARM64") && arm_said.contains("RESOLUTE_VERSION"),
        "an ARM64 download that failed does not say a release may be published without the best-effort ARM64 build: {arm_said}"
    );
}

#[test]
fn the_installer_restarts_the_unit_that_is_enabled_and_says_why_one_would_not() {
    let dir = resolute::storage::scratch::root().join(format!("installer-restart-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let calls = dir.join("calls");
    let installer = crate_root().join("install/install.sh");
    let service = dir.join("resolute.service");
    std::fs::create_dir_all(&dir).unwrap();
    let executable = std::fs::canonicalize(env!("CARGO_BIN_EXE_resolute")).unwrap();
    std::fs::write(&service, format!("[Service]\nExecStart={} daemon start\nRestrictSUIDSGID=true\n", executable.display())).unwrap();
    let stubs: Vec<(&str, bool, std::path::PathBuf)> = [("resolute.socket", false), ("resolute.service", false), ("resolute.service", true)]
        .into_iter()
        .enumerate()
        .map(|(n, (enabled, restart_fails))| {
            let bin = dir.join(format!("bin-{n}"));
            std::fs::create_dir_all(&bin).expect("a scratch directory");
            std::os::unix::fs::symlink(&executable, bin.join("resolute")).unwrap();
            let stub = bin.join("systemctl");
            std::fs::write(
                &stub,
                format!(
                    "#!/bin/sh\necho \"$*\" >> '{}'\ncase \"$2 $3\" in\n  \"is-enabled {enabled}\") exit 0 ;;\n  is-enabled*) exit 1 ;;\n  list-unit-files*) echo \"resolute.service enabled\" ;;\n  \"show --property=FragmentPath\") echo \"{}\" ;;\n  \"restart resolute.service\") {} ;;\n  restart*) echo \"Unit $3 not found.\" >&2; exit 5 ;;\nesac\nexit 0\n",
                    calls.display(),
                    service.display(),
                    if restart_fails { "echo 'Job failed: resource limit.' >&2; exit 1" } else { "exit 0" }
                ),
            )
            .expect("a systemctl stand-in");
            let mut mode = std::fs::metadata(&stub).expect("metadata").permissions();
            std::os::unix::fs::PermissionsExt::set_mode(&mut mode, 0o755);
            std::fs::set_permissions(&stub, mode).expect("executable");
            (enabled, restart_fails, bin)
        })
        .collect();
    let run = |enabled: &str, restart_fails: bool| {
        let bin = &stubs.iter().find(|(e, f, _)| *e == enabled && *f == restart_fails).expect("a stub written up front").2;
        let _ = std::fs::remove_file(&calls);
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
        let out = Command::new("sh")
            .arg("-c")
            .arg(format!("RESOLUTE_INSTALL_SOURCED=1 . '{}'\nrestart_if_enabled\n", installer.display()))
            .env("PATH", path)
            .env("RESOLUTE_INSTALL_DIR", bin)
            .output()
            .expect("sh runs");
        (
            String::from_utf8_lossy(&out.stderr).to_string(),
            reads::absent_or_read(&calls),
        )
    };
    let (socket_said, socket_calls) = run("resolute.socket", false);
    let (service_said, service_calls) = run("resolute.service", false);
    let (failed_said, _) = run("resolute.service", true);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(socket_calls.contains("restart resolute.service") && socket_said.is_empty(), "the control failed: {socket_said} {socket_calls}");
    assert!(
        service_calls.contains("restart resolute.service") && !service_said.contains("Could not restart"),
        "with only the service enabled the installer restarted another unit and told the operator to start it: {service_said} {service_calls}"
    );
    assert!(
        failed_said.contains("resource limit") && failed_said.contains("systemctl --user status resolute.service"),
        "a restart that failed was reported without what systemctl said: {failed_said}"
    );
}

fn the_quick_check_with_path(tag: &str, path: &std::path::Path) -> String {
    let home = resolute::storage::scratch::root().join(format!("bash-on-path-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let ran = Command::new(env!("CARGO_BIN_EXE_resolute"))
        .args(["setup", "doctor"])
        .env("RESOLUTE_HOME", &home)
        .env("NO_COLOR", "1")
        .env("PATH", path)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("the binary runs");
    let _ = std::fs::remove_dir_all(&home);
    format!("{}{}", String::from_utf8_lossy(&ran.stdout), String::from_utf8_lossy(&ran.stderr))
}

#[test]
fn a_machine_without_bash_is_told_the_bash_tool_cannot_run_and_how_to_add_it() {
    let bare = resolute::storage::scratch::root().join(format!("bash-on-path-bare-{}", std::process::id()));
    std::fs::create_dir_all(&bare).unwrap();
    let without = the_quick_check_with_path("without", &bare);
    let _ = std::fs::remove_dir_all(&bare);
    assert!(without.contains("optional deps"), "the control failed: the quick check did not list optional dependencies:\n{without}");
    assert!(
        without.contains("Bash tool unavailable") && without.contains("apk add bash"),
        "on a machine with no bash (Alpine has none), the quick check does not say the Bash tool cannot run or how to add bash:\n{without}"
    );
    let has_bash = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).find(|dir| dir.join("bash").is_file());
    let Some(dir) = has_bash else {
        enforcement::stood_down("the control with bash present", Some("this host has no bash on PATH"), "this gate on a host with bash");
        return;
    };
    let with = the_quick_check_with_path("with", &dir);
    assert!(with.contains("optional deps") || with.contains("[ ok ]"), "the control failed: the quick check did not run with bash present:\n{with}");
    assert!(!with.contains("Bash tool unavailable") && !with.contains("apk add bash"), "a machine with bash is told the Bash tool cannot run:\n{with}");
}

#[test]
fn a_package_stops_and_names_the_user_units_setup_writes_and_no_others() {
    let home = resolute::storage::scratch::root().join(format!("stop-units-{}", std::process::id()));
    let units = home.join(".config/systemd/user");
    std::fs::create_dir_all(&units).expect("a user unit folder");
    let starting = "[Service]\nExecStart=/usr/bin/resolute daemon start\n";
    for (name, body) in [
        ("resolute.service", starting),
        ("resolute-1a2b3c4d.service", starting),
        ("resolute-nightly.service", starting),
        ("resolute-ffffffff.service", "[Service]\nExecStart=/usr/local/bin/other daemon start\n"),
        ("resolute-1A2B3C4D.service", starting),
        ("resolute-1a2b3c4d5.service", starting),
    ] {
        std::fs::write(units.join(name), body).expect("a unit");
    }
    let script = crate_root().join("packaging/stop-daemons.sh");
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!(". '{}'; resolute_user_units '{}'", script.display(), home.display()))
        .output()
        .expect("sh runs");
    let _ = std::fs::remove_dir_all(&home);
    let mut named: Vec<String> = String::from_utf8_lossy(&out.stdout).lines().map(str::to_string).collect();
    named.sort();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(
        named,
        ["resolute", "resolute-1a2b3c4d"],
        "the package stops and names other units than the ones setup writes (resolute, and resolute-<eight lowercase hex> for a data root of its own) that start /usr/bin/resolute"
    );
}

#[test]
fn an_upgrade_stops_only_the_units_running_and_names_them_to_start_again() {
    let stop = read("packaging/stop-daemons.sh");
    let (_, body) = stop.split_once("stop_every_daemon() {").expect("stop-daemons.sh defines stop_every_daemon");
    let (sweep, _) = body.split_once("kill -TERM").expect("stop_every_daemon ends each daemon");
    let every_unit = sweep.find("resolute_user_units").expect("the removal still stops every unit setup wrote");
    let only_on_removal = sweep.find("= removal ]").expect("every unit setup wrote is stopped on any call, upgrade included");
    assert!(only_on_removal < every_unit, "every unit setup wrote is stopped before the call is known to be a removal");
    assert!(sweep.contains("unit_running \"/proc/$pid/cgroup\""), "the unit a running daemon was started by is not read from its cgroup file, so an upgrade cannot name it to start again");
    assert!(sweep.contains("started_again "), "the units an upgrade stopped are not kept per user, so it cannot say who starts what again");
    for script in ["packaging/build-deb.sh", "packaging/build-rpm.sh"] {
        let text = read(script);
        let removals: Vec<&str> = text.lines().filter(|line| line.contains("stop_every_daemon") && !line.contains("()")).collect();
        assert!(removals.iter().any(|line| line.contains("stop_every_daemon removal")), "{script} does not say its removal is a removal, so it stops only the running units");
        assert!(removals.iter().any(|line| !line.contains("removal")), "{script} calls every stop a removal, so an upgrade stops every unit setup wrote and leaves them down");
        assert!(text.contains("say_how_to_start_again"), "{script} does not tell each user what their upgrade stopped");
        assert!(!text.contains("$STARTED_TOO"), "{script} still prints one list of units for every user");
    }
}

#[test]
fn the_unit_a_daemon_runs_under_is_read_from_the_cgroup_shapes_systemd_writes() {
    let dir = resolute::storage::scratch::root().join(format!("cgroup-shapes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let script = crate_root().join("packaging/stop-daemons.sh");
    let shapes: &[(&str, &str, &str)] = &[
        ("hashed", "0::/user.slice/user-1000.slice/user@1000.service/app.slice/resolute-1a2b3c4d.service\n", "resolute-1a2b3c4d"),
        ("default", "0::/user.slice/user-1000.slice/user@1000.service/app.slice/resolute.service\n", "resolute"),
        ("a login shell", "0::/user.slice/user-1000.slice/session-3.scope\n", ""),
        ("cgroup v1", "12:pids:/user.slice/user-1000.slice/user@1000.service/app.slice/resolute-5e6f7a8b.service\n1:name=systemd:/user.slice/user-1000.slice/user@1000.service/app.slice/resolute-5e6f7a8b.service\n", "resolute-5e6f7a8b"),
        ("an operator's own unit", "0::/user.slice/user-1000.slice/user@1000.service/app.slice/resolute-nightly.service\n", ""),
        ("uppercase", "0::/user.slice/user-1000.slice/user@1000.service/app.slice/resolute-1A2B3C4D.service\n", ""),
        ("nine digits", "0::/user.slice/user-1000.slice/user@1000.service/app.slice/resolute-1a2b3c4d5.service\n", ""),
    ];
    let mut wrong = Vec::new();
    for (named, body, wanted) in shapes {
        let file = dir.join("cgroup");
        std::fs::write(&file, body).expect("a cgroup file");
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!(". '{}'; unit_running '{}'", script.display(), file.display()))
            .output()
            .expect("sh runs");
        let got = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if got != *wanted {
            wrong.push(format!("{named}: read `{got}`, wanted `{wanted}`"));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(wrong.is_empty(), "the unit a daemon runs under is misread from what systemd writes in its cgroup file:\n  {}", wrong.join("\n  "));
}

#[test]
fn each_user_is_told_to_start_again_the_sockets_of_their_own_daemons() {
    let script = crate_root().join("packaging/stop-daemons.sh");
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!(
            ". '{}'; STOPPED_UNITS=''; started_again owner resolute; started_again owner resolute-1a2b3c4d; started_again ops resolute; started_again owner resolute-1a2b3c4d; say_how_to_start_again",
            script.display()
        ))
        .output()
        .expect("sh runs");
    let said = String::from_utf8_lossy(&out.stdout).to_string();
    let lines: Vec<&str> = said.lines().collect();
    assert_eq!(lines.len(), 2, "one line per user who had a daemon stopped, not one list for everyone: {said}");
    let owner = lines.iter().find(|line| line.contains("owner")).unwrap_or_else(|| panic!("owner is not told: {said}"));
    let ops = lines.iter().find(|line| line.contains("ops")).unwrap_or_else(|| panic!("ops is not told: {said}"));
    assert!(owner.ends_with("systemctl --user daemon-reload && systemctl --user start resolute.socket resolute-1a2b3c4d.socket"), "owner is not told to start the sockets the upgrade stopped, once each: {owner}");
    assert!(ops.ends_with("systemctl --user daemon-reload && systemctl --user start resolute.socket"), "ops is told to start another user's unit, or a service instead of its socket: {ops}");
}

#[test]
fn a_user_whose_only_daemon_ran_under_its_own_unit_is_told_only_that_socket() {
    let script = crate_root().join("packaging/stop-daemons.sh");
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!(". '{}'; STOPPED_UNITS=''; started_again admin resolute-1a2b3c4d; say_how_to_start_again", script.display()))
        .output()
        .expect("sh runs");
    let said = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        said.trim_end().ends_with("systemctl --user daemon-reload && systemctl --user start resolute-1a2b3c4d.socket") && !said.contains("resolute.socket"),
        "a user whose daemon ran under resolute-1a2b3c4d is told to start resolute.socket too, a unit that was not running: {said}"
    );
}

#[test]
fn a_stopped_daemon_records_only_the_unit_its_cgroup_names() {
    let dir = resolute::storage::scratch::root().join(format!("cgroup-recorded-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let hashed = dir.join("hashed");
    let shell = dir.join("shell");
    std::fs::write(&hashed, "0::/user.slice/user-1000.slice/user@1000.service/app.slice/resolute-1a2b3c4d.service\n").expect("a cgroup file");
    std::fs::write(&shell, "0::/user.slice/user-1000.slice/session-3.scope\n").expect("a cgroup file");
    let script = crate_root().join("packaging/stop-daemons.sh");
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!(
            ". '{}'; STOPPED_UNITS=''; record_the_unit_to_be_started_again admin '{}'; record_the_unit_to_be_started_again peer '{}'; say_how_to_start_again",
            script.display(),
            hashed.display(),
            shell.display()
        ))
        .output()
        .expect("sh runs");
    let _ = std::fs::remove_dir_all(&dir);
    let said = String::from_utf8_lossy(&out.stdout).to_string();
    let admin = said.lines().find(|line| line.contains("admin")).unwrap_or_default();
    let peer = said.lines().find(|line| line.contains("peer")).unwrap_or_default();
    assert!(admin.ends_with("start resolute-1a2b3c4d.socket"), "the unit recorded for admin's daemon is not only the one its cgroup names: {said}{}", String::from_utf8_lossy(&out.stderr));
    assert!(peer.ends_with("start resolute.socket"), "a daemon started outside a unit is not recorded as the default unit: {said}");
    let stop = read("packaging/stop-daemons.sh");
    let (_, body) = stop.split_once("stop_every_daemon() {").expect("stop-daemons.sh defines stop_every_daemon");
    let (sweep, _) = body.split_once("kill -TERM").expect("stop_every_daemon ends each daemon");
    assert!(sweep.contains("record_the_unit_to_be_started_again "), "stop_every_daemon does not record through the function this row measures");
}

#[test]
fn a_removal_held_up_by_a_running_daemon_says_resolute_was_not_removed() {
    let stop = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/stop-daemons.sh");
    let said = |mode: &str| {
        let script = format!(". {}; resolute_daemons() {{ echo 4242; }}; owner_of() {{ echo tester; }}; sleep() {{ :; }}; kill() {{ :; }}; record_the_unit_to_be_started_again() {{ :; }}; stop_every_daemon {mode}; echo exit:$?", stop.display());
        let output = std::process::Command::new("/bin/sh").args(["-c", &script]).stdin(std::process::Stdio::null()).output().unwrap();
        format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
    };
    let upgrade = said("");
    assert!(upgrade.contains("The binary was not replaced.") && upgrade.contains("exit:1"), "the control failed: an upgrade held up by a daemon does not say the binary was kept: {upgrade}");
    let removal = said("removal");
    assert!(removal.contains("exit:1"), "the control failed: a removal held up by a daemon did not stop the package step: {removal}");
    assert!(removal.contains("Resolute was not removed.") && !removal.contains("binary was not replaced"), "an apt remove held up by a running daemon says the binary was not replaced, the upgrade's words: {removal}");
}
