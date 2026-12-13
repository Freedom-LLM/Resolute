#[path = "common/reads.rs"]
mod reads;
#[path = "common/release_key.rs"]
mod release_key;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn on_this_host(tool: &str) {
    let found = Command::new("sh")
        .args(["-c", &format!("command -v {tool}")])
        .stdout(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    assert!(found, "{tool} is not on this host, so this gate cannot build the package it checks and must not say the check holds");
}

fn run(command: &mut Command) -> (bool, String) {
    let output = command.stdin(Stdio::null()).output().expect("the command starts");
    let body = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    println!("exit: {:?}\n{body}", output.status.code());
    (output.status.success(), body)
}

struct Packaging {
    root: PathBuf,
    artifact: PathBuf,
    key: String,
}

impl Packaging {
    fn staged(arch: &str) -> Self {
        let root = resolute::storage::scratch::root().join(format!(
            "package-carries-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        for file in [
            "packaging/build-deb.sh",
            "packaging/build-rpm.sh",
            "packaging/artifact.sh",
            "packaging/apparmor/resolute",
            "packaging/apparmor/manage.sh",
            "packaging/readback.sh",
            "packaging/stop-daemons.sh",
            "packaging/data-root.sh",
            "packaging/user-units.sh",
            "packaging/systemd/resolute.service",
            "packaging/systemd/resolute.socket",
            "LICENSE",
            "THIRD-PARTY-LICENSES",
            "VERSION",
        ] {
            let to = root.join(file);
            std::fs::create_dir_all(to.parent().expect("a parent")).expect("a directory");
            std::fs::copy(crate_root().join(file), &to).expect("a copy");
        }
        let version = reads::must_read(&root.join("VERSION")).trim().to_string();
        let dist = root.join("dist");
        std::fs::create_dir_all(&dist).expect("dist");
        let artifact = dist.join(format!("resolute-v{version}-{arch}-linux-musl"));
        std::fs::write(&artifact, "#!/bin/sh\necho built\n").expect("an artifact");
        let (ok, out) = run(Command::new("sh")
            .arg("-c")
            .arg(format!("sha256sum '{0}' > '{0}.sha256'", artifact.file_name().expect("a name").to_string_lossy()))
            .current_dir(&dist));
        assert!(ok, "the control failed: a checksum could not be written: {out}");
        let key = release_key::signed_by_a_test_key(&artifact, "signature of the staged artifact");
        Self { root, artifact, key }
    }

    fn build(&self, script: &str, arch: &str) -> (bool, String) {
        run(Command::new("sh").arg(self.root.join("packaging").join(script)).arg(arch).env("RESOLUTE_BUILD_HOST", "packager").env("RESOLUTE_MINISIGN_PUBKEY", &self.key))
    }

    fn packages(&self, suffix: &str) -> Vec<PathBuf> {
        reads::absent_or_list(&self.root.join("dist"))
            .into_iter()
            .map(|entry| entry.path())
            .filter(|path| path.to_string_lossy().ends_with(suffix))
            .collect()
    }
}

impl Drop for Packaging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn carried_by_the_deb(deb: &Path) -> String {
    carried_file_of_the_deb(deb, "usr/bin/resolute")
}

fn carried_file_of_the_deb(deb: &Path, file: &str) -> String {
    let out = deb.with_extension("unpacked");
    let (ok, said) = run(Command::new("dpkg-deb").arg("-x").arg(deb).arg(&out));
    assert!(ok, "the control failed: the deb could not be unpacked: {said}");
    reads::absent_or_read(&out.join(file))
}

fn signature_of(staged: &Packaging) -> String {
    reads::must_read(Path::new(&format!("{}.minisig", staged.artifact.display())))
}

#[test]
fn a_deb_installs_the_signature_of_the_binary_it_carries_beside_it() {
    on_this_host("dpkg-deb");
    let staged = Packaging::staged("x86_64");
    let (ok, out) = staged.build("build-deb.sh", "amd64");
    assert!(ok, "the control failed: {out}");
    let deb = &staged.packages(".deb")[0];
    assert_eq!(
        carried_file_of_the_deb(deb, "usr/bin/resolute.minisig"),
        signature_of(&staged),
        "the deb does not install the binary's signature beside it, so `resolute version --verify` on a package install finds none"
    );
}

#[test]
fn a_package_is_not_made_from_a_binary_that_has_not_been_signed() {
    on_this_host("dpkg-deb");
    on_this_host("rpmbuild");
    for (script, arch, suffix) in [("build-deb.sh", "amd64", ".deb"), ("build-rpm.sh", "x86_64", ".rpm")] {
        let staged = Packaging::staged("x86_64");
        std::fs::remove_file(format!("{}.minisig", staged.artifact.display())).expect("the signature removed");
        let (ok, out) = staged.build(script, arch);
        assert!(!ok, "{script} made a package around a binary with no signature, which installs a binary that cannot verify itself:\n{out}");
        assert!(out.contains("has no signature beside it"), "{out}");
        assert!(staged.packages(suffix).is_empty(), "{script} left a package in dist for the signer to find");
    }
}

#[test]
fn a_package_is_not_made_from_a_binary_whose_signature_does_not_verify() {
    on_this_host("dpkg-deb");
    on_this_host("rpmbuild");
    on_this_host("minisign");
    for (script, arch, suffix) in [("build-deb.sh", "amd64", ".deb"), ("build-rpm.sh", "x86_64", ".rpm")] {
        let staged = Packaging::staged("x86_64");
        let (ok, out) = staged.build(script, arch);
        assert!(ok, "the control failed: {script} refused a binary its release key signed:\n{out}");
        for built in staged.packages(suffix) {
            std::fs::remove_file(built).expect("the control's package removed");
        }
        release_key::signed_by_a_test_key(&staged.artifact, "signature of the staged artifact");
        let (ok, out) = staged.build(script, arch);
        assert!(!ok, "{script} packaged a binary whose signature was made by another key, so a swapped binary with a fresh signature and checksum ships:\n{out}");
        assert!(out.contains("does not verify against the release public key"), "{out}");
        assert!(out.contains("is not signed by any trusted, unrevoked key"), "the packaging refusal hides the verifier's actual reason: {out}");
        assert!(staged.packages(suffix).is_empty(), "{script} left a package in dist for the signer to find");
    }
}

#[test]
fn a_package_is_not_made_without_the_release_key_to_check_its_binary() {
    on_this_host("dpkg-deb");
    let staged = Packaging::staged("x86_64");
    let (ok, out) = run(Command::new("sh").arg(staged.root.join("packaging").join("build-deb.sh")).arg("amd64").env("RESOLUTE_BUILD_HOST", "packager").env_remove("RESOLUTE_MINISIGN_PUBKEY"));
    assert!(!ok, "build-deb.sh packaged a binary with no release key to check its signature against:\n{out}");
    assert!(out.contains("RESOLUTE_MINISIGN_PUBKEY"), "{out}");
    assert!(staged.packages(".deb").is_empty(), "a deb was left in dist for the signer to find");
}

#[test]
fn an_rpm_installs_the_signature_of_the_binary_it_carries_beside_it() {
    on_this_host("rpmbuild");
    on_this_host("rpm2cpio");
    let staged = Packaging::staged("x86_64");
    let (ok, out) = staged.build("build-rpm.sh", "x86_64");
    assert!(ok, "the control failed: {out}");
    let rpm = &staged.packages(".rpm")[0];
    let (ok, said) = run(Command::new("sh")
        .arg("-c")
        .arg(format!("rpm2cpio '{}' | cpio -i --to-stdout --quiet ./usr/bin/resolute.minisig", rpm.display())));
    assert!(ok, "the rpm does not install the binary's signature beside it: {said}");
    assert!(said.contains("signature of the staged artifact"), "the rpm installs some other file as the signature: {said}");
}

#[test]
fn control_a_deb_carries_the_binary_that_was_built() {
    on_this_host("dpkg-deb");
    let staged = Packaging::staged("x86_64");
    let (ok, out) = staged.build("build-deb.sh", "amd64");
    assert!(ok, "the control failed: a deb of a checked artifact was not built: {out}");
    let debs = staged.packages(".deb");
    assert_eq!(debs.len(), 1, "{out}");
    assert_eq!(carried_by_the_deb(&debs[0]), reads::must_read(&staged.artifact));
}

#[test]
fn a_deb_is_not_built_from_an_artifact_that_changed_after_its_build() {
    on_this_host("dpkg-deb");
    let staged = Packaging::staged("x86_64");
    std::fs::write(&staged.artifact, "#!/bin/sh\necho changed\n").expect("a change after the build");
    let (ok, out) = staged.build("build-deb.sh", "amd64");
    assert!(!ok, "a deb was built around a binary that no longer matches the checksum its build wrote:\n{out}");
    assert!(out.contains("changed after the build"), "{out}");
    assert!(staged.packages(".deb").is_empty(), "a deb was left in dist for the signer to find");
}

#[test]
fn a_deb_is_not_built_from_an_artifact_with_no_build_checksum() {
    on_this_host("dpkg-deb");
    let staged = Packaging::staged("x86_64");
    std::fs::remove_file(format!("{}.sha256", staged.artifact.display())).expect("the checksum removed");
    let (ok, out) = staged.build("build-deb.sh", "amd64");
    assert!(!ok, "a deb was built around a binary nothing checked:\n{out}");
    assert!(out.contains("has no checksum beside it"), "{out}");
}

#[test]
fn a_deb_refreshes_existing_users_without_reloading_globally() {
    on_this_host("dpkg-deb");
    let staged = Packaging::staged("x86_64");
    let (ok, out) = staged.build("build-deb.sh", "amd64");
    assert!(ok, "the control failed: {out}");
    let deb = &staged.packages(".deb")[0];
    let control = deb.with_extension("control");
    let (ok, said) = run(Command::new("dpkg-deb").arg("-e").arg(deb).arg(&control));
    assert!(ok, "the control failed: the package scripts could not be read: {said}");
    let postinst = reads::must_read(&control.join("postinst"));
    assert!(
        !postinst.contains("--global daemon-reload"),
        "postinst runs `systemctl --global daemon-reload`, which systemd refuses for --global every time, and hides the refusal:\n{postinst}"
    );
    assert!(postinst.contains("restart_enabled_user_daemons") && postinst.contains("systemd-check-home") && postinst.contains("systemd-refresh"), "postinst does not select installed accounts and refresh their units:\n{postinst}");
    for script in ["preinst", "prerm"] {
        let body = reads::must_read(&control.join(script));
        assert!(
            body.contains("systemctl --user daemon-reload && systemctl --user start"),
            "{script} tells the user to start the daemon again without reloading the unit files the upgrade replaced:\n{body}"
        );
    }
}

#[test]
fn an_rpm_is_not_built_from_an_artifact_that_changed_after_its_build_and_carries_the_one_that_was_built() {
    on_this_host("rpmbuild");
    on_this_host("rpm2cpio");
    let staged = Packaging::staged("x86_64");
    let (ok, out) = staged.build("build-rpm.sh", "x86_64");
    assert!(ok, "the control failed: an rpm of a checked artifact was not built: {out}");
    let rpms = staged.packages(".rpm");
    assert_eq!(rpms.len(), 1, "{out}");
    let (ok, said) = run(Command::new("sh")
        .arg("-c")
        .arg(format!("rpm2cpio '{}' | cpio -i --to-stdout --quiet ./usr/bin/resolute", rpms[0].display())));
    assert!(ok, "the control failed: the rpm could not be read: {said}");
    assert!(said.contains("echo built"), "the rpm does not carry the binary that was built: {said}");

    let changed = Packaging::staged("x86_64");
    std::fs::write(&changed.artifact, "#!/bin/sh\necho changed\n").expect("a change after the build");
    let (ok, out) = changed.build("build-rpm.sh", "x86_64");
    assert!(!ok, "an rpm was built around a binary that no longer matches the checksum its build wrote:\n{out}");
    assert!(out.contains("changed after the build"), "{out}");
}

#[test]
fn a_deb_built_where_fakeroot_is_missing_still_installs_its_files_as_root() {
    on_this_host("dpkg-deb");
    let staged = Packaging::staged("x86_64");
    let tools = staged.root.join("tools-without-fakeroot");
    std::fs::create_dir_all(&tools).unwrap();
    for dir in ["/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
        for entry in reads::absent_or_list(Path::new(dir)) {
            let name = entry.file_name();
            if name == "fakeroot" || tools.join(&name).exists() {
                continue;
            }
            let _ = std::os::unix::fs::symlink(entry.path(), tools.join(&name));
        }
    }
    let (ok, out) = run(Command::new("sh").arg(staged.root.join("packaging").join("build-deb.sh")).arg("amd64").env("RESOLUTE_BUILD_HOST", "packager").env("RESOLUTE_MINISIGN_PUBKEY", &staged.key).env("PATH", &tools));
    assert!(ok, "the control failed: {out}");
    let deb = &staged.packages(".deb")[0];
    let (ok, listing) = run(Command::new("dpkg-deb").arg("-c").arg(deb));
    assert!(ok, "the control failed: {listing}");
    let binary = listing.lines().find(|line| line.ends_with("./usr/bin/resolute")).unwrap_or_default().to_string();
    assert!(binary.contains(" root/root "), "a deb built without fakeroot installs /usr/bin/resolute owned by the builder: {binary}");
}

fn configure_without_existing_user_units(staged: &Packaging, postinst: &str) -> String {
    let bin = staged.root.join("fresh-install-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let getent = bin.join("getent");
    std::fs::write(&getent, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&getent, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    run(Command::new("sh").arg("-c").arg(postinst).arg("postinst").arg("configure")
        .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()))).1
}

#[test]
fn a_fresh_deb_install_leaves_starting_at_login_to_the_question_setup_asks() {
    on_this_host("dpkg-deb");
    let staged = Packaging::staged("x86_64");
    let (ok, out) = staged.build("build-deb.sh", "amd64");
    assert!(ok, "the control failed: {out}");
    let deb = &staged.packages(".deb")[0];
    let control = deb.with_extension("control");
    let (ok, said) = run(Command::new("dpkg-deb").arg("-e").arg(deb).arg(&control));
    assert!(ok, "the control failed: {said}");
    let system = staged.root.join("system-config-absent.toml");
    let postinst = reads::must_read(&control.join("postinst")).replace("/etc/resolute/config.toml", &system.display().to_string());
    let told = configure_without_existing_user_units(&staged, &postinst);
    assert!(told.contains("resolute setup"), "the control failed: a fresh install does not name resolute setup: {told}");
    assert!(
        !told.contains("enable --now resolute"),
        "a fresh install tells the user to switch the packaged units on by hand after resolute setup, though setup asks whether to start Resolute at login (default no) and writes and switches on the units itself, and a host with no systemd user manager has none to switch on: {told}"
    );
    assert!(told.contains("Start Resolute automatically on login?"), "a fresh install does not say which setup question starts Resolute at login: {told}");
}

#[test]
fn a_deb_whose_system_moves_the_data_root_does_not_tell_the_user_to_enable_a_socket_that_listens_elsewhere() {
    on_this_host("dpkg-deb");
    let staged = Packaging::staged("x86_64");
    let (ok, out) = staged.build("build-deb.sh", "amd64");
    assert!(ok, "the control failed: {out}");
    let deb = &staged.packages(".deb")[0];
    let control = deb.with_extension("control");
    let (ok, said) = run(Command::new("dpkg-deb").arg("-e").arg(deb).arg(&control));
    assert!(ok, "the control failed: {said}");
    let system = staged.root.join("system-config.toml");
    let postinst = reads::must_read(&control.join("postinst")).replace("/etc/resolute/config.toml", &system.display().to_string());
    let told = |config: Option<&str>| {
        let _ = std::fs::remove_file(&system);
        if let Some(body) = config {
            std::fs::write(&system, body).unwrap();
        }
        configure_without_existing_user_units(&staged, &postinst)
    };
    let moved = told(Some("data_root = \"/srv/resolute-data\"\n"));
    assert!(moved.contains("do not enable it") && moved.contains("resolute setup") && !moved.contains("enable --now resolute"), "{moved}");
    let plain = told(None);
    assert!(plain.contains("resolute setup") && !plain.contains("do not enable it"), "the control: with no data_root the plain next steps are shown: {plain}");
    let rpm = reads::must_read(&crate_root().join("packaging/build-rpm.sh"));
    let post = rpm.split("%post\n").nth(1).unwrap_or_default();
    assert!(post.contains("next_steps") && !post.split("%pre").next().unwrap_or_default().contains("enable --now resolute"), "the rpm's %post gives fixed instructions that ignore data_root");
}
