use std::ffi::OsStr;
use std::path::Path;

fn executable(path: &Path) -> Option<std::fs::Metadata> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: the terminated pathname remains valid throughout the access check.
        let permitted = unsafe {
            libc::faccessat(libc::AT_FDCWD, path.as_ptr(), libc::X_OK, libc::AT_EACCESS) == 0
        };
        if !permitted {
            return None;
        }
    }
    Some(metadata)
}

fn same_executable(left: &Path, left_metadata: &std::fs::Metadata, right: &Path, right_metadata: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = (left, right);
        left_metadata.dev() == right_metadata.dev() && left_metadata.ino() == right_metadata.ino()
    }
    #[cfg(not(unix))]
    {
        let _ = (left_metadata, right_metadata);
        std::fs::canonicalize(left).ok().zip(std::fs::canonicalize(right).ok()).is_some_and(|(left, right)| left == right)
    }
}

fn running_executable() -> Option<(std::path::PathBuf, std::fs::Metadata)> {
    let current = std::env::current_exe().ok()?;
    let named = executable(&current)?;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let image = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_CLOEXEC).open("/proc/self/exe").ok()?.metadata().ok()?;
        if !same_executable(&current, &named, Path::new("/proc/self/exe"), &image) { return None; }
        Some((current, image))
    }
    #[cfg(not(target_os = "linux"))]
    Some((current, named))
}

fn quoted_executable(path: &Path) -> Option<String> {
    executable(path)?;
    let path = path.to_str()?;
    if path.contains('\'') || path.chars().any(char::is_control) {
        return None;
    }
    let mut quoted = String::from("\"");
    for character in path.chars() {
        if matches!(character, '\\' | '"' | '$' | '`') {
            quoted.push('\\');
        }
        quoted.push(character);
    }
    quoted.push('"');
    Some(quoted)
}

fn spelling_from_identity(
    current: &Path,
    identity: &std::fs::Metadata,
    search: Option<&OsStr>,
    working_directory: &Path,
) -> Option<String> {
    if let Some(search) = search {
        for directory in std::env::split_paths(search) {
            let directory = if directory.is_absolute() {
                directory
            } else if working_directory.is_absolute() {
                working_directory.join(directory)
            } else {
                return quoted_executable(current);
            };
            let candidate = directory.join("resolute");
            if let Some(metadata) = executable(&candidate) {
                return if same_executable(current, identity, &candidate, &metadata) {
                    Some("resolute".into())
                } else {
                    quoted_executable(current)
                };
            }
        }
    }
    quoted_executable(current)
}

#[cfg(test)]
fn spelling_for(current: &Path, search: Option<&OsStr>, working_directory: &Path) -> Option<String> {
    spelling_from_identity(current, &executable(current)?, search, working_directory)
}

pub(crate) fn runtime_path() -> Option<String> {
    let (current, identity) = running_executable()?;
    let spelling = quoted_executable(&current)?;
    let (after, after_identity) = running_executable()?;
    (after == current && same_executable(&current, &identity, &after, &after_identity)).then_some(spelling)
}

fn executable_in_roots(path: &Path, identity: &std::fs::Metadata, roots: &[std::path::PathBuf]) -> bool {
    path.is_absolute()
        && roots.iter().any(|root| path.starts_with(root))
        && path.canonicalize().ok().is_some_and(|resolved| roots.iter().any(|root| resolved.starts_with(root)))
        && executable(path).is_some_and(|metadata| same_executable(path, &metadata, path, identity))
}

fn executable_spelling_in_roots(
    current: &Path,
    identity: &std::fs::Metadata,
    search: Option<&OsStr>,
    working_directory: &Path,
    roots: &[std::path::PathBuf],
) -> Option<String> {
    if !executable_in_roots(current, identity, roots) { return None; }
    let spelling = spelling_from_identity(current, identity, search, working_directory)?;
    if spelling != "resolute" { return Some(spelling); }
    let candidate = search.into_iter().flat_map(std::env::split_paths)
        .map(|directory| if directory.is_absolute() { directory } else { working_directory.join(directory) })
        .map(|directory| directory.join("resolute"))
        .find(|candidate| executable(candidate).is_some());
    if candidate.is_some_and(|candidate| executable_in_roots(&candidate, identity, roots)) {
        Some(spelling)
    } else {
        quoted_executable(current)
    }
}

pub(crate) fn runtime_spelling(working_directory: &Path) -> Option<String> {
    let search = std::env::var_os("PATH")
        .filter(|search| std::env::split_paths(search).all(|directory| directory.is_absolute()));
    let (current, identity) = running_executable()?;
    let candidate = executable_spelling_in_roots(&current, &identity, search.as_deref(), working_directory, &crate::sandbox::spawn::system_paths())?;
    let release = crate::taxonomy::allowlist::Allowlist::release();
    let admitted = ["manual", "help"]
        .into_iter()
        .all(|subcommand| {
            let command = format!("{candidate} {subcommand}");
            crate::sandbox::classifier::on_allowlist(&command, &release)
                && crate::taxonomy::bash::classify_command(&command, &release)
                    == crate::taxonomy::bash::Outcome::Base(crate::events::ActionClass::Evidence)
        });
    let (after, after_identity) = running_executable()?;
    (admitted && after == current && same_executable(&current, &identity, &after, &after_identity)).then_some(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_guidance_omits_a_running_image_that_evidence_cannot_execute() {
        if crate::sandbox::landlock::abi() < 3 && !crate::sandbox::spawn::Sandbox::available() {
            crate::enforcement::stood_down("manual guidance execution boundary", Some("neither Landlock ABI 3 nor namespaces are available"), "crates/resolute/ops/verify-sandbox-in-container.sh configured for exact library selector context::manual_command::tests::manual_guidance_omits_a_running_image_that_evidence_cannot_execute");
            return;
        }
        if let Some(reason) = crate::enforcement::scratch_short_of(4096) {
            crate::enforcement::stood_down("manual guidance execution fixture", Some(&reason), "this filtered library gate after the operator frees fixture space");
            return;
        }
        let current = std::env::current_exe().unwrap();
        assert!(!crate::sandbox::spawn::system_paths().iter().any(|root| current.starts_with(root)), "the operator must run this gate from its owned checkout target outside the system executable roots");
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let fixture = Fixture(crate::storage::scratch::root().join(format!("manual-execution-{}", crate::session::live::new_id())));
        std::fs::create_dir_all(&fixture.0).unwrap();
        let confinement = crate::sandbox::run::Confinement {
            evidence: true, deny_network: true, egress_bridge: false,
            ..crate::sandbox::run::Confinement::standard().in_its_own_tree()
        };
        let egress = crate::security::egress::Allowlist::nothing();
        let control = crate::sandbox::run::confined("/bin/sh", &["-c", "printf manual-system-control"], &fixture.0, confinement, &egress).unwrap();
        assert_eq!(control.exit_code, Some(0), "the ordinary system executable control failed: {}", String::from_utf8_lossy(&control.stderr));
        assert_eq!(control.stdout, b"manual-system-control");
        let alias = runtime_path().expect("the running image control must retain its exact executable identity");
        let command = format!("{alias} manual permissions");
        assert!(crate::sandbox::classifier::on_allowlist(&command, &crate::taxonomy::allowlist::Allowlist::release()), "the exact image control was not admitted by the release allowlist");
        let refused = crate::sandbox::run::confined("/bin/sh", &["-c", &command], &fixture.0, confinement, &egress).unwrap();
        assert!(matches!(refused.exit_code, Some(126 | 127)), "the outside-system image was not refused by the unchanged evidence execution policy: {:?}", refused.exit_code);
        eprintln!("measured ordinary system executable control and admitted exact running-image command refused by evidence with exit {:?}", refused.exit_code);
        assert!(runtime_spelling(&fixture.0).is_none(), "manual guidance named an admitted running image that evidence cannot execute");
    }

    #[test]
    fn runtime_manual_guidance_uses_only_admitted_exact_executable_commands() {
        #[cfg(target_os = "linux")]
        let image_mode = std::env::var("RESOLUTE_MANUAL_IMAGE_PROBE").ok();
        #[cfg(target_os = "linux")]
        if let Some(mode) = image_mode.as_deref() {
            if let Some(reason) = crate::enforcement::scratch_short_of(4096) {
                crate::enforcement::stood_down("running manual image identity", Some(&reason), "install-matrix.py after the operator frees fixture space");
                return;
            }
            let current = std::env::current_exe().unwrap();
            let root = std::path::PathBuf::from(std::env::var_os("RESOLUTE_MANUAL_IMAGE_ROOT").unwrap()).canonicalize().unwrap();
            assert_eq!(root.file_name().unwrap(), "manual-image-fixtures");
            assert!(current.starts_with(&root) && current.file_name().is_some_and(|name| name == "resolute"), "image mutation requires an owned executable hardlink fixture");
            assert!(matches!(mode, "unlink" | "counterfeit" | "rename" | "replace"));
            if matches!(mode, "rename" | "replace") {
                std::fs::rename(&current, current.with_file_name("resolute-held")).unwrap();
            } else {
                std::fs::remove_file(&current).unwrap();
            }
            if matches!(mode, "counterfeit" | "replace") {
                use std::os::unix::fs::PermissionsExt;
                let counterfeit = if mode == "counterfeit" { std::env::current_exe().unwrap() } else { current.clone() };
                std::fs::write(&counterfeit, b"#!/bin/sh\nprintf counterfeit-manual-image\n").unwrap();
                std::fs::set_permissions(&counterfeit, std::fs::Permissions::from_mode(0o700)).unwrap();
                if mode == "counterfeit" { std::fs::hard_link(&counterfeit, &current).unwrap(); }
                let mapped = std::fs::File::open("/proc/self/exe").unwrap().metadata().unwrap();
                let named = executable(&counterfeit).expect("counterfeit control must be executable");
                assert!(!same_executable(&counterfeit, &named, Path::new("/proc/self/exe"), &mapped));
                let command = format!("{} manual permissions", quoted_executable(&counterfeit).unwrap());
                assert!(!crate::taxonomy::allowlist::Allowlist::release().covers(&command), "a different executable acquired the mapped image's manual authority");
            }
            eprintln!("manual-image-probe {}", serde_json::json!({"mode":mode,"before":current.to_string_lossy(),"after":std::env::current_exe().unwrap().to_string_lossy()}));
        }
        let directory = std::env::current_dir().unwrap();
        let spelling = runtime_spelling(&directory);
        #[cfg(target_os = "linux")]
        if let Some(mode) = image_mode.as_deref() {
            if matches!(mode, "unlink" | "counterfeit") { assert!(spelling.is_none(), "deleted running image acquired an executable spelling"); }
            else {
                assert!(runtime_path().is_some(), "a renamed mapped image lost its identity control");
                assert!(spelling.is_none(), "an outside-system renamed image acquired executable guidance");
            }
        }
        let environment = crate::context::Environment {
            model_id: "fixture".into(), os: "linux".into(), working_directory: directory.to_str().unwrap().into(), shell: None,
            operator: None, agent_name: None, time_zone: None, operator_has_an_address: false, today_utc: None,
            sandbox: None, reachable_agents: Vec::new(), unavailable: Vec::new(),
        };
        let prompt = crate::context::system_slot("fixture", &environment);
        let listing = crate::cli::manual_cmd::read_the_manual(&[]).lines.join("\n");
        let missing = crate::cli::manual_cmd::read_the_manual(&["absentmanualsearchfixture"]).lines.join("\n");
        if let Some(executable) = &spelling {
            assert!(!executable.contains('\''));
            if std::env::var_os("PATH").is_some_and(|search| std::env::split_paths(&search).any(|directory| !directory.is_absolute())) {
                assert_ne!(executable, "resolute", "relative search entries can be removed from a managed tool environment");
            }
            assert!(prompt.contains(&format!("run `{executable} manual <words>`")));
            assert!(listing.contains(&format!("`{executable} manual <words>`")));
            assert!(missing.contains(&format!("`{executable} manual`")));
            for subcommand in ["manual", "help"] {
                let command = format!("{executable} {subcommand} permissions");
                assert!(crate::sandbox::classifier::on_allowlist(&command, &crate::taxonomy::allowlist::Allowlist::release()));
                assert_eq!(crate::taxonomy::bash::classify_command(&command, &crate::taxonomy::allowlist::Allowlist::release()), crate::taxonomy::bash::Outcome::Base(crate::events::ActionClass::Evidence));
            }
        } else {
            assert!(prompt.contains("ask the operator to restore the running executable"));
            assert!(listing.contains("Ask the operator to restore the running executable"));
            assert!(missing.contains("ask the operator to restore the running executable"));
        }
        for subcommand in ["manual", "help"] {
            let alias = runtime_path();
            let command = alias.as_ref().map(|alias| format!("{alias} {subcommand} permissions"));
            let release = crate::taxonomy::allowlist::Allowlist::release();
            if let Some(command) = &command {
                assert!(release.covers(command));
                assert!(!crate::taxonomy::allowlist::Allowlist::switched_off().covers(command));
                let replaced = crate::taxonomy::allowlist::Allowlist::from_config(&crate::config::from_str_for_test("[bash_allowlist]\ncommands = ['cat']\n"));
                assert!(!replaced.covers(command));
                assert!(!release.chosen_by_the_operator(command));
                let alias = alias.as_ref().unwrap();
                assert!(!release.covers(&format!("{alias} {subcommand}ised permissions")));
                assert!(!release.covers(&format!("{alias}suffix {subcommand} permissions")));
                let mut changed_case = alias.clone();
                if let Some((at, character)) = changed_case.char_indices().find(|(_, character)| character.is_ascii_alphabetic()) {
                    let replacement = if character.is_ascii_lowercase() { character.to_ascii_uppercase() } else { character.to_ascii_lowercase() };
                    changed_case.replace_range(at..at + 1, &replacement.to_string());
                    assert!(!release.covers(&format!("{changed_case} {subcommand} permissions")));
                }
            }
            eprintln!("manual-install-probe {}", serde_json::json!({"current":std::env::current_exe().unwrap().to_string_lossy(),"current_bytes":std::env::current_exe().unwrap().as_os_str().as_encoded_bytes(),"path":std::env::var_os("PATH").map(|path|path.to_string_lossy().into_owned()),"spelling":spelling.as_deref(),"subcommand":subcommand,"alias":alias,"admitted":command.as_ref().map(|command|crate::sandbox::classifier::on_allowlist(command,&release)),"class":command.as_ref().map(|command|format!("{:?}",crate::taxonomy::bash::classify_command(command,&release)))}));
        }
    }

    #[test]
    fn emitted_manual_spelling_passes_the_existing_release_reader() {
        let guidance = runtime_spelling(&std::env::current_dir().unwrap());
        let spelling = guidance.unwrap_or_else(|| runtime_path().expect("test executable identity is an admitted fixture"));
        for subcommand in ["manual", "help"] {
            assert!(crate::sandbox::classifier::on_allowlist(
                &format!("{spelling} {subcommand}"),
                &crate::taxonomy::allowlist::Allowlist::release()
            ));
            assert_eq!(
                crate::taxonomy::bash::classify_command(
                    &format!("{spelling} {subcommand}"),
                    &crate::taxonomy::allowlist::Allowlist::release()
                ),
                crate::taxonomy::bash::Outcome::Base(crate::events::ActionClass::Evidence)
            );
        }
    }

    #[test]
    fn the_running_executable_manual_and_help_use_only_retained_entries() {
        use crate::taxonomy::allowlist::Allowlist;
        let path = runtime_path().expect("running test executable is readable");
        for subcommand in ["manual", "help"] {
            let command = format!("{path} {subcommand} permissions");
            assert!(
                crate::sandbox::classifier::on_allowlist(&command, &Allowlist::release()),
                "{command}"
            );
            assert!(
                !crate::sandbox::classifier::on_allowlist(&command, &Allowlist::switched_off()),
                "{command}"
            );
            let restricted = Allowlist::from_config(&crate::config::from_str_for_test(
                "[bash_allowlist]\ncommands = ['cat']\n",
            ));
            assert!(!restricted.covers(&command), "{command}");
            let retained = Allowlist::from_config(&crate::config::from_str_for_test(&format!(
                "[bash_allowlist]\ncommands = ['resolute {subcommand}']\n"
            )));
            assert!(
                crate::sandbox::classifier::on_allowlist(&command, &retained),
                "{command}"
            );
            assert!(!retained.chosen_by_the_operator(&command), "{command}");
            let other = if subcommand == "manual" {
                "help"
            } else {
                "manual"
            };
            let only_other = Allowlist::from_config(&crate::config::from_str_for_test(&format!(
                "[bash_allowlist]\ncommands = ['resolute {other}']\n"
            )));
            assert!(!only_other.covers(&command), "{command}");

            assert!(
                !Allowlist::release().chosen_by_the_operator(&command),
                "{command}"
            );
            assert_eq!(
                crate::taxonomy::bash::classify_command(&command, &Allowlist::release()),
                crate::taxonomy::bash::Outcome::Base(crate::events::ActionClass::Evidence)
            );
        }
        for command in [
            format!("{path} manualised permissions"),
            format!("{path} manual permissions > result"),
        ] {
            assert!(
                !crate::sandbox::classifier::on_allowlist(&command, &Allowlist::release()),
                "{command}"
            );
        }
    }
}

#[cfg(test)]
#[cfg(unix)]
mod identity_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    struct Fixture(PathBuf);

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn executable_guidance_keeps_both_system_origin_and_first_search_identity() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4096) {
            crate::enforcement::stood_down("manual system origin fixtures", Some(&reason), "this filtered library gate after the operator frees scratch space");
            return;
        }
        let fixture = Fixture(crate::storage::scratch::root().join(format!("manual-origins-{}", crate::session::live::new_id())));
        let system = fixture.0.join("system");
        let outside = fixture.0.join("outside");
        std::fs::create_dir_all(&system).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let current = system.join("resolute");
        std::fs::write(&current, b"mapped image").unwrap();
        std::fs::set_permissions(&current, std::fs::Permissions::from_mode(0o700)).unwrap();
        let identity = executable(&current).unwrap();
        let roots = [system.clone()];
        assert!(executable_in_roots(&current, &identity, &roots));
        let alias = outside.join("resolute");
        std::fs::hard_link(&current, &alias).unwrap();
        assert!(same_executable(&current, &identity, &alias, &executable(&alias).unwrap()));
        assert!(!executable_in_roots(&alias, &identity, &roots));
        let external = outside.join("other");
        std::fs::write(&external, b"different image").unwrap();
        std::fs::set_permissions(&external, std::fs::Permissions::from_mode(0o700)).unwrap();
        let escape = system.join("escape");
        std::os::unix::fs::symlink(&external, &escape).unwrap();
        assert!(!executable_in_roots(&escape, &executable(&external).unwrap(), &roots));
        assert!(!executable_in_roots(&current, &executable(&external).unwrap(), &roots));
        let inside = std::env::join_paths([&system]).unwrap();
        assert_eq!(executable_spelling_in_roots(&current, &identity, Some(&inside), &fixture.0, &roots), Some("resolute".into()));
        let shadowed = std::env::join_paths([&outside, &system]).unwrap();
        assert_eq!(executable_spelling_in_roots(&current, &identity, Some(&shadowed), &fixture.0, &roots), quoted_executable(&current));
        assert!(executable_spelling_in_roots(&alias, &identity, Some(&inside), &fixture.0, &roots).is_none());
        std::fs::remove_file(&alias).unwrap();
        std::fs::hard_link(&external, &alias).unwrap();
        assert_eq!(executable_spelling_in_roots(&current, &identity, Some(&shadowed), &fixture.0, &roots), quoted_executable(&current));
    }

    #[test]
    fn bare_manual_spelling_requires_the_first_executable_search_match() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down(
                "manual executable identity fixtures",
                Some(&reason),
                "this filtered library gate after the operator frees scratch space",
            );
            return;
        }
        let fixture = Fixture(
            crate::storage::scratch::root().join(format!("manual-spelling-{}", std::process::id())),
        );
        std::fs::create_dir(&fixture.0).unwrap();
        let current = fixture.0.join("running executable");
        std::fs::write(&current, b"x").unwrap();
        std::fs::set_permissions(&current, std::fs::Permissions::from_mode(0o700)).unwrap();
        let same = fixture.0.join("same");
        let different = fixture.0.join("different");
        let inert = fixture.0.join("inert");
        for directory in [&same, &different, &inert] {
            std::fs::create_dir(directory).unwrap();
        }
        std::fs::hard_link(&current, same.join("resolute")).unwrap();
        std::fs::write(different.join("resolute"), b"y").unwrap();
        std::fs::set_permissions(
            different.join("resolute"),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        std::fs::write(inert.join("resolute"), b"z").unwrap();
        std::fs::set_permissions(
            inert.join("resolute"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        for directories in [vec![&same], vec![&inert, &same]] {
            let search = std::env::join_paths(directories).unwrap();
            assert_eq!(
                spelling_for(&current, Some(&search), &fixture.0),
                Some("resolute".into())
            );
        }
        for directories in [vec![&different], vec![&different, &same], vec![&inert]] {
            let search = std::env::join_paths(directories).unwrap();
            assert_eq!(
                spelling_for(&current, Some(&search), &fixture.0),
                quoted_executable(&current)
            );
        }
        assert_eq!(
            spelling_for(&current, None, &fixture.0),
            quoted_executable(&current)
        );
        for name in [
            "two  spaces",
            "dollar$word",
            "back`tick",
            "double\"quote",
            "back\\slash",
        ] {
            let path = fixture.0.join(name);
            std::fs::hard_link(&current, &path).unwrap();
            let spelling = spelling_for(&path, None, &fixture.0).unwrap();
            assert!(spelling.starts_with('"') && spelling.ends_with('"'));
            assert_eq!(
                crate::sandbox::catastrophic::words_as_the_shell_reads_them(&spelling),
                Some(vec![path.to_str().unwrap().to_owned()])
            );
        }
        let apostrophe = fixture.0.join("apostrophe's");
        std::fs::hard_link(&current, &apostrophe).unwrap();
        assert!(spelling_for(&apostrophe, None, &fixture.0).is_none());
        let control = fixture.0.join("line\nbreak");
        std::fs::hard_link(&current, &control).unwrap();
        assert!(spelling_for(&control, None, &fixture.0).is_none());
        for relative in [OsStr::new(""), OsStr::new(".")] {
            assert_eq!(
                spelling_for(&current, Some(relative), &same),
                Some("resolute".into())
            );
            assert_eq!(
                spelling_for(&current, Some(relative), &different),
                quoted_executable(&current)
            );
            assert_eq!(
                spelling_for(
                    &current,
                    Some(relative),
                    Path::new("unknown-relative-directory")
                ),
                quoted_executable(&current)
            );
        }
        let matching_search = std::env::join_paths([&same]).unwrap();
        assert_eq!(
            spelling_for(&control, Some(&matching_search), &fixture.0),
            Some("resolute".into())
        );
        use std::os::unix::ffi::OsStringExt;
        let nonunicode = fixture
            .0
            .join(std::ffi::OsString::from_vec(vec![b'r', 0xff]));
        std::fs::hard_link(&current, &nonunicode).unwrap();
        assert!(spelling_for(&nonunicode, None, &fixture.0).is_none());
        assert_eq!(
            spelling_for(&nonunicode, Some(&matching_search), &fixture.0),
            Some("resolute".into())
        );
        std::fs::remove_file(&current).unwrap();
        assert!(spelling_for(&current, None, &fixture.0).is_none());
    }
}
