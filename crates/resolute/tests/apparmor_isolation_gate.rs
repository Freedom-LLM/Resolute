use std::process::{Command, Stdio};

#[test]
fn the_packaged_profile_parses_and_is_attached_only_to_resolute() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/apparmor/resolute");
    let profile = std::fs::read_to_string(&path).expect("the package carries the profile");
    let status = Command::new("/usr/sbin/apparmor_parser").args(["--skip-kernel-load", "--skip-read-cache"]).arg(&path).stdin(Stdio::null()).status().unwrap();
    assert!(status.success());
    let invalid = resolute::storage::scratch::root().join(format!("apparmor-invalid-{}", std::process::id()));
    std::fs::write(&invalid, profile.replace("userns,", "userns BROKEN_RULE," )).unwrap();
    let control = Command::new("/usr/sbin/apparmor_parser").args(["--skip-kernel-load", "--skip-read-cache"]).arg(&invalid).stdin(Stdio::null()).output().unwrap();
    std::fs::remove_file(invalid).unwrap();
    assert!(!control.status.success(), "the parser control accepted an invalid rule");
    let tokens: Vec<_> = profile.split_whitespace().collect();
    assert_eq!(tokens, ["abi", "<abi/4.0>,", "profile", "resolute", "/usr/bin/resolute", "flags=(unconfined)", "{", "userns,", "}"]);
}

#[path = "common/enforcement.rs"]
mod enforcement;
#[path = "common/release_key.rs"]
mod release_key;

#[test]
fn install_and_remove_use_the_same_profile_path() {
    let root = resolute::storage::scratch::root().join(format!("resolute-apparmor-lifecycle-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let asset = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/apparmor");
    let destination = root.join("profile");
    let manage = std::fs::read_to_string(asset.join("manage.sh")).unwrap().replace("/etc/apparmor.d/resolute", destination.to_str().unwrap());
    let enabled = root.join("apparmor-enabled");
    std::fs::write(&enabled, "Y\n").unwrap();
    let loaded = root.join("profiles");
    let run = |parser: &str, kernel_lists: &str| {
        std::fs::write(&loaded, kernel_lists).unwrap();
        let script = format!("resolute_apparmor_enabled_file={}\nresolute_apparmor_profiles_file={}\n{manage}\ninstall() {{ echo install:$4:$5; cp \"$4\" \"$5\"; }}\napparmor_parser() {{ echo parser:$1:$2; {parser} }}\nrm() {{ echo remove:$2; command rm \"$@\"; }}\nresolute_profile_install \"$1\"; echo installed:$?\nresolute_profile_remove; echo removed:$?\n", enabled.display(), loaded.display());
        let output = Command::new("sh").args(["-c", &script, "gate"]).arg(asset.join("resolute")).stdin(Stdio::null()).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let (asset_shown, destination_shown) = (asset.join("resolute").display().to_string(), destination.display().to_string());
    assert_eq!(
        run("true;", "resolute (unconfined)\n"),
        format!("install:{asset_shown}:{destination_shown}\nparser:-r:{destination_shown}\ninstalled:0\nparser:-R:{destination_shown}\nremove:{destination_shown}\nremoved:0\n")
    );
    assert!(!destination.exists());
    assert_eq!(
        run("true;", "other (enforce)\n"),
        format!("install:{asset_shown}:{destination_shown}\nparser:-r:{destination_shown}\ninstalled:0\nremove:{destination_shown}\nremoved:0\n"),
        "a profile the kernel does not list was handed to the parser to unload, which fails on a host whose AppArmor cannot read it and stops the package's removal"
    );
    assert_eq!(
        run("return 1;", "resolute (unconfined)\n"),
        format!("install:{asset_shown}:{destination_shown}\nparser:-r:{destination_shown}\nremove:{destination_shown}\ninstalled:1\nremoved:0\n"),
        "a profile the parser refused to load was left in place, where a later unload fails on it"
    );
    assert!(!destination.exists(), "a profile the parser refused to load was left in /etc/apparmor.d");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn doctor_names_namespaces_landlock_and_reduced_protection() {
    use resolute::setup::isolation::isolation_doctor_line;
    assert_eq!(isolation_doctor_line(true, 0), "Namespace isolation is active.");
    let fallback = isolation_doctor_line(false, 4);
    assert!(fallback.contains("Landlock") && fallback.contains("network access") && fallback.contains("resolute setup"));
    let missing = isolation_doctor_line(false, 0);
    assert!(missing.contains("Protection is reduced") && missing.contains("resolute setup"));
}

#[test]
fn declining_the_profile_leaves_setup_usable() {
    let mut prompt = resolute::setup::prompt::Scripted::new(&["n"]);
    resolute::setup::isolation::offer_namespace_profile(&mut prompt).unwrap();
    if !resolute::sandbox::spawn::Sandbox::available() {
        let said = prompt.output();
        if said.contains("AppArmor profile: not offered") {
            assert!(!prompt.exhausted(), "setup asked about a profile it could not install for a binary the operator can replace:\n{said}");
            assert!(said.contains("root-owned") && said.contains("sysctl"), "{said}");
        } else {
            assert!(prompt.exhausted());
            assert!(said.contains("declined") && said.contains("Landlock"));
        }
    }
}

#[test]
fn the_kernel_can_load_and_remove_the_profile_in_a_container() {
    if std::env::var_os("RESOLUTE_APPARMOR_CONTAINER").is_none() {
        enforcement::stood_down("AppArmor kernel profile load and removal", Some("host profile loading is reserved for the isolated container verification"), "crates/resolute/ops/verify-apparmor-in-container.sh");
        return;
    }
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/apparmor/resolute");
    let profile = std::fs::read_to_string(path).unwrap().replace("profile resolute /usr/bin/resolute", "profile resolute-container-verification /tmp/resolute-container-verification");
    let temporary = resolute::storage::scratch::root().join("resolute-container-verification.profile");
    std::fs::write(&temporary, profile).unwrap();
    let loaded = Command::new("apparmor_parser").arg("-r").arg(&temporary).stdin(Stdio::null()).status().unwrap();
    let removed = Command::new("apparmor_parser").arg("-R").arg(&temporary).stdin(Stdio::null()).status().unwrap();
    std::fs::remove_file(temporary).unwrap();
    assert!(loaded.success() && removed.success());
}

fn the_profile_parser() -> Option<std::path::PathBuf> {
    std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .chain(["/usr/sbin", "/sbin"].map(std::path::PathBuf::from))
        .map(|dir| dir.join("apparmor_parser"))
        .find(|candidate| candidate.is_file())
}

#[test]
fn built_packages_carry_the_parsed_profile_and_matching_lifecycle() {
    fn copy_tree(source: &std::path::Path, destination: &std::path::Path) {
        std::fs::create_dir_all(destination).unwrap();
        for entry in std::fs::read_dir(source).unwrap() {
            let entry = entry.unwrap();
            let target = destination.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() { copy_tree(&entry.path(), &target); }
            else { std::fs::copy(entry.path(), target).unwrap(); }
        }
    }
    fn output(command: &mut std::process::Command) -> std::process::Output {
        let done = command.stdin(std::process::Stdio::null()).output().unwrap();
        assert!(done.status.success(), "{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
        done
    }
    let source = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = resolute::storage::scratch::root().join(format!("apparmor-built-packages-{}", std::process::id()));
    copy_tree(&source.join("packaging"), &root.join("packaging"));
    for name in ["LICENSE", "THIRD-PARTY-LICENSES", "VERSION"] { std::fs::copy(source.join(name), root.join(name)).unwrap(); }
    let version = std::fs::read_to_string(root.join("VERSION")).unwrap().trim().to_string();
    let dist = root.join("dist");
    std::fs::create_dir_all(&dist).unwrap();
    let artifact = format!("resolute-v{version}-x86_64-linux-musl");
    std::fs::write(dist.join(&artifact), "#!/bin/sh\necho fixture\n").unwrap();
    let checksum = output(std::process::Command::new("sha256sum").arg(&artifact).current_dir(&dist));
    std::fs::write(dist.join(format!("{artifact}.sha256")), checksum.stdout).unwrap();
    let key = release_key::signed_by_a_test_key(&dist.join(&artifact), "fixture signature");
    output(std::process::Command::new("sh").arg(root.join("packaging/build-deb.sh")).arg("amd64").env("RESOLUTE_MINISIGN_PUBKEY", &key));
    output(std::process::Command::new("sh").arg(root.join("packaging/build-rpm.sh")).arg("x86_64").env("RESOLUTE_MINISIGN_PUBKEY", &key));
    let expected = std::fs::read(source.join("packaging/apparmor/resolute")).unwrap();
    for extension in ["deb", "rpm"] {
        let package = std::fs::read_dir(&dist).unwrap().map(|entry| entry.unwrap().path()).find(|path| path.extension().is_some_and(|found| found == extension)).unwrap();
        let unpacked = root.join(format!("unpacked-{extension}"));
        std::fs::create_dir_all(&unpacked).unwrap();
        if extension == "deb" {
            output(std::process::Command::new("dpkg-deb").arg("-x").arg(&package).arg(&unpacked));
            let control = root.join("deb-control");
            output(std::process::Command::new("dpkg-deb").arg("-e").arg(&package).arg(&control));
            for (name, verb) in [("postinst", "resolute_profile_install"), ("prerm", "resolute_profile_remove")] {
                let text = std::fs::read_to_string(control.join(name)).unwrap();
                assert!(text.contains("/etc/apparmor.d/resolute") && text.contains(verb));
            }
        } else {
            let mut producer = std::process::Command::new("rpm2cpio").arg(&package).stdout(std::process::Stdio::piped()).spawn().unwrap();
            let extracted = std::process::Command::new("cpio").arg("-id").current_dir(&unpacked).stdin(producer.stdout.take().unwrap()).output().unwrap();
            assert!(extracted.status.success(), "{}", String::from_utf8_lossy(&extracted.stderr));
            assert!(producer.wait().unwrap().success());
            let lifecycle = output(std::process::Command::new("rpm").args(["-qp", "--scripts"]).arg(&package));
            let text = String::from_utf8_lossy(&lifecycle.stdout);
            assert!(text.contains("/etc/apparmor.d/resolute") && text.contains("resolute_profile_install") && text.contains("resolute_profile_remove"));
        }
        assert_eq!(std::fs::read(unpacked.join("usr/share/resolute/apparmor/resolute")).unwrap(), expected);
        match the_profile_parser() {
            Some(parser) => { output(std::process::Command::new(parser).args(["--skip-kernel-load", "--skip-read-cache"]).arg(unpacked.join("usr/share/resolute/apparmor/resolute"))); }
            None => enforcement::stood_down("the packaged AppArmor profile parses", Some("apparmor_parser is not installed on this host"), "this gate on a host with the apparmor package"),
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

fn the_install_on(kernel_says: Option<&str>, tag: &str) -> (bool, String, bool) {
    let root = resolute::storage::scratch::root().join(format!("apparmor-host-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("empty-path")).unwrap();
    let asset = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/apparmor");
    let destination = root.join("etc/apparmor.d/resolute");
    let enabled = root.join("apparmor-enabled");
    if let Some(said) = kernel_says {
        std::fs::write(&enabled, said).unwrap();
    }
    let manage = std::fs::read_to_string(asset.join("manage.sh")).unwrap().replace("/etc/apparmor.d/resolute", destination.to_str().unwrap());
    let script = format!("resolute_apparmor_enabled_file={}\n{manage}\nresolute_profile_install \"$1\"\necho exit:$?", enabled.display());
    let output = Command::new("/bin/sh")
        .args(["-c", &script, "gate"])
        .arg(asset.join("resolute"))
        .env("PATH", format!("{}:/usr/bin:/bin", root.join("empty-path").display()))
        .env_remove("BASH_ENV")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    let written = destination.exists();
    std::fs::remove_dir_all(root).unwrap();
    (said.contains("exit:0"), said, written)
}

#[test]
fn a_host_whose_kernel_has_no_apparmor_is_not_told_to_install_it_or_given_a_profile() {
    let parser_here = ["/usr/bin/apparmor_parser", "/bin/apparmor_parser"].iter().any(|path| std::path::Path::new(path).exists());
    if !parser_here {
        let (_, said, written) = the_install_on(Some("Y\n"), "enabled");
        assert!(said.contains("install apparmor") && written, "the control failed: a kernel with AppArmor and no parser is not told to install it: {said}");
    }
    for (kernel, tag) in [(None, "absent"), (Some("N\n"), "disabled")] {
        let (succeeded, said, written) = the_install_on(kernel, tag);
        assert!(
            !said.contains("apparmor_parser") && !said.to_lowercase().contains("install apparmor"),
            "a host whose kernel has no AppArmor ({tag}) is told to install AppArmor, which on Fedora and RHEL (SELinux) is neither possible nor needed: {said}"
        );
        assert!(!written, "a host whose kernel has no AppArmor ({tag}) is given /etc/apparmor.d/resolute, which nothing there loads");
        assert!(succeeded, "the package step reports a failure on a host with no AppArmor ({tag}): {said}");
    }
}

fn a_failed_load_says(landlock_answer: &str, parser: &str, profiles_listed: bool, tag: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let root = resolute::storage::scratch::root().join(format!("apparmor-landlock-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let stubs = root.join("stubs");
    std::fs::create_dir_all(&stubs).unwrap();
    let asset = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/apparmor");
    let destination = root.join("etc/apparmor.d/resolute");
    let enabled = root.join("apparmor-enabled");
    std::fs::write(&enabled, "Y\n").unwrap();
    let profiles = root.join("profiles");
    if profiles_listed {
        std::fs::write(&profiles, "other (enforce)\n").unwrap();
    }
    let resolute = stubs.join("resolute");
    std::fs::write(&resolute, format!("#!/bin/sh\n[ \"$1 $2\" = \"doctor --landlock\" ] || exit 1\n{landlock_answer}\n")).unwrap();
    std::fs::set_permissions(&resolute, std::fs::Permissions::from_mode(0o755)).unwrap();
    if !parser.is_empty() {
        let stub = stubs.join("apparmor_parser");
        std::fs::write(&stub, format!("#!/bin/sh\n{parser}\n")).unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let manage = std::fs::read_to_string(asset.join("manage.sh")).unwrap().replace("/etc/apparmor.d/resolute", destination.to_str().unwrap());
    let script = format!("resolute_apparmor_enabled_file={}\nresolute_apparmor_profiles_file={}\n{manage}\nresolute_profile_install \"$1\"\necho exit:$?", enabled.display(), profiles.display());
    let output = Command::new("/bin/sh")
        .args(["-c", &script, "gate"])
        .arg(asset.join("resolute"))
        .env("PATH", format!("{}:/usr/bin:/bin", stubs.display()))
        .env_remove("BASH_ENV")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    std::fs::remove_dir_all(root).unwrap();
    format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
}

#[test]
fn a_profile_that_did_not_load_says_landlock_holds_only_where_the_doctor_finds_it() {
    for (parser, listed, path) in [("exit 1", true, "refused"), ("exit 1", false, "no-interface"), ("", true, "no-parser")] {
        let holds = a_failed_load_says("exit 0", parser, listed, &format!("{path}-holds"));
        assert!(holds.contains("exit:1") && (holds.contains("not loaded") || holds.contains("could not be loaded")), "the control failed: the {path} path did not report a profile that was not loaded: {holds}");
        assert!(holds.contains("Landlock remains in force"), "a host whose Landlock the doctor finds is not told Landlock remains in force ({path}): {holds}");
        let without = a_failed_load_says("exit 6", parser, listed, &format!("{path}-without"));
        assert!(!without.contains("Landlock remains in force"), "a host with no usable Landlock is told Landlock remains in force ({path}): {without}");
        assert!(without.contains("no Landlock") && without.contains("user namespaces") && without.contains("resolute doctor"), "a host with no usable Landlock is not told what does hold ({path}): {without}");
        let unknown = a_failed_load_says("echo 'usage: resolute doctor [--json] [--fix]' >&2; exit 1", parser, listed, &format!("{path}-unknown"));
        assert!(!unknown.contains("Landlock remains in force") && unknown.contains("resolute doctor"), "a host whose Landlock could not be asked about is told it holds, or not where to look ({path}): {unknown}");
    }
}

#[test]
fn the_doctor_answers_whether_landlock_holds_without_making_a_data_root() {
    let home = resolute::storage::scratch::root().join(format!("landlock-answer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_resolute"))
        .args(["doctor", "--landlock"])
        .env("HOME", &home)
        .env_remove("RESOLUTE_HOME")
        .current_dir(&home)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let made: Vec<_> = std::fs::read_dir(&home).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    std::fs::remove_dir_all(&home).unwrap();
    let said = String::from_utf8_lossy(&output.stdout).into_owned();
    let holds = resolute::sandbox::landlock::abi() >= 3;
    assert_eq!(output.status.code(), Some(if holds { 0 } else { 6 }), "doctor's Landlock answer disagrees with the ABI this host offers ({}): {said}{}", resolute::sandbox::landlock::abi(), String::from_utf8_lossy(&output.stderr));
    assert!(said.contains(&format!("Landlock ABI {}", resolute::sandbox::landlock::abi())), "the answer does not name the ABI it read: {said}");
    assert!(made.is_empty(), "asking whether Landlock holds made {made:?} in the home directory, which a package step must not leave in root's home");
}

#[test]
fn a_host_without_apparmor_is_told_why_no_profile_was_installed() {
    let (succeeded, said, written) = the_install_on(Some("N\n"), "disabled-said");
    assert!(succeeded && !written, "the control failed: a host without AppArmor was given a profile or failed the package step: {said}");
    assert!(said.contains("No AppArmor profile was installed"), "a host without AppArmor installs the package and nothing says the profile was skipped: {said}");
}
