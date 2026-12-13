#[path = "common/reads.rs"]
mod reads;

#[path = "common/release_host.rs"]
mod release_host;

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
    assert!(
        found,
        "{tool} is not on this host, so this gate cannot publish the release it checks and must not say the check holds"
    );
}

fn run(command: &mut Command) -> (bool, String) {
    let output = command
        .stdin(Stdio::null())
        .output()
        .expect("the command starts");
    let body = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    println!("exit: {:?}\n{body}", output.status.code());
    (output.status.success(), body)
}

struct Release {
    root: PathBuf,
    version: String,
}

impl Release {
    fn staged() -> Self {
        on_this_host("minisign");
        let root = resolute::storage::scratch::root().join(format!(
            "latest-names-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["ops", "install", "dist"] {
            std::fs::create_dir_all(root.join(dir)).expect("a release directory");
        }
        std::fs::copy(crate_root().join("ops/sign-release.sh"), root.join("ops/sign-release.sh")).expect("the signer");
        std::fs::copy(crate_root().join("install/install.sh"), root.join("install/install.sh")).expect("the installer");
        std::fs::copy(crate_root().join("VERSION"), root.join("VERSION")).expect("the version");
        let version = std::fs::read_to_string(root.join("VERSION")).expect("a version").trim().to_string();
        let (ok, out) = run(Command::new("minisign")
            .args(["-G", "-W", "-s"])
            .arg(root.join("test.key"))
            .arg("-p")
            .arg(root.join("test.pub")));
        assert!(ok, "could not generate a signing key: {out}");
        Self { root, version }
    }

    fn artifact(&self, tag: &str) -> PathBuf {
        self.named(&format!("resolute-{tag}-x86_64-linux-musl"))
    }

    fn named(&self, name: &str) -> PathBuf {
        self.root.join("dist").join(name)
    }

    fn stage(&self, tag: &str) {
        self.stage_named(&format!("resolute-{tag}-x86_64-linux-musl"));
    }

    fn public_key(&self) -> String {
        std::fs::read_to_string(self.root.join("test.pub"))
            .expect("the public key")
            .lines()
            .nth(1)
            .expect("a minisign public key file has the key on its second line")
            .trim()
            .to_string()
    }

    fn stage_named(&self, name: &str) {
        self.stage_built_with(name, &self.public_key());
    }

    fn stage_built_with(&self, name: &str, key: &str) {
        std::fs::write(self.named(name), format!("#!/bin/sh\nKEY={key}\nLOCATION=https://release.example.com\necho resolute\n")).expect("an artifact");
        let mut mode = std::fs::metadata(self.named(name)).expect("the artifact").permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut mode, 0o755);
        std::fs::set_permissions(self.named(name), mode).expect("an executable artifact");
        let (ok, out) = run(Command::new("sh")
            .arg("-c")
            .arg(format!("sha256sum '{name}' > '{name}.sha256'"))
            .current_dir(self.root.join("dist")));
        assert!(ok, "the control failed: a checksum could not be written: {out}");
    }

    fn sign(&self) -> (bool, String) {
        run(Command::new("sh")
            .arg(self.root.join("ops/sign-release.sh"))
            .env("RESOLUTE_SECRET_KEY", self.root.join("test.key"))
            .env("RESOLUTE_RELEASE_BASE_URL", "https://release.example.com"))
    }

    fn latest(&self) -> Option<String> {
        let at = self.root.join("dist/latest.txt");
        match reads::absent_or_try_read(&at) {
            Ok(text) if text.is_empty() && !at.exists() => None,
            Ok(text) => Some(text.trim().to_string()),
            Err(why) => panic!("{}", why),
        }
    }
}

impl Drop for Release {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn the_installer_fetches_latest_from(script: &Path, host: &release_host::ReleaseHost, into: &Path) -> String {
    let driver = format!(
        "RESOLUTE_INSTALL_SOURCED=1 . '{}'\nversion=\"$(resolve_version)\" || exit 1\narch=x86_64\ntarget=\"${{arch}}-linux-${{LIBC}}\"\nartifact=\"resolute-${{version}}-${{target}}\"\nfetch \"$BASE_URL/download/${{version}}/${{artifact}}\" '{}'\nfetch \"$BASE_URL/download/${{version}}/${{artifact}}.minisig\" '{}.minisig'\nprintf '%s' \"$artifact\"\n",
        script.display(),
        into.display(),
        into.display()
    );
    let mut command = Command::new("sh");
    command.arg("-c").arg(&driver).env("RESOLUTE_BASE_URL", host.base_url());
    host.trusted_by(&mut command);
    let (ok, out) = run(&mut command);
    assert!(ok, "the installer could not resolve and fetch latest from the release location: {out}");
    out.trim().to_string()
}

#[test]
fn control_latest_names_an_artifact_the_signer_signed_and_the_installer_would_fetch() {
    let release = Release::staged();
    let tag = format!("v{}", release.version);
    release.stage(&tag);
    let (ok, out) = release.sign();
    assert!(ok, "{out}");
    let latest = release.latest().expect("latest.txt was written");
    let assets = release.root.join("dist/publish").join(&tag);
    assert_eq!(
        reads::absent_or_try_read(&assets.join("latest.txt")).map(|text| text.trim().to_string()),
        Ok(latest.clone()),
        "the release's assets in {} do not carry the latest.txt the signer wrote",
        assets.display()
    );
    let host = release_host::ReleaseHost::serve(&release.root.join("github"));
    host.attach(&assets);
    host.latest_is(&latest);
    let landed = release.root.join("fetched");
    let fetched = the_installer_fetches_latest_from(&release.root.join("install/install.sh"), &host, &landed);
    let artifact = assets.join(&fetched);
    assert!(
        artifact.is_file(),
        "latest.txt says {latest}, the installer would fetch {fetched}, and the release's assets hold no such file: {:?}",
        reads::absent_or_list(&assets)
            .iter()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect::<Vec<String>>()
    );
    assert!(
        PathBuf::from(format!("{}.minisig", artifact.display())).is_file(),
        "the artifact latest names has no signature beside it"
    );
    assert_eq!(
        std::fs::read(&landed).expect("the fetched artifact"),
        std::fs::read(&artifact).expect("the signed artifact"),
        "what the installer fetched through the release location's redirects is not the artifact the signer signed"
    );
    assert_eq!(
        std::fs::read(format!("{}.minisig", landed.display())).expect("the fetched signature"),
        std::fs::read(format!("{}.minisig", artifact.display())).expect("the written signature"),
        "the signature the installer fetched is not the one the signer wrote"
    );
    assert!(
        host.asked_for("/releases/latest/download/latest.txt"),
        "the installer did not read latest from the latest release's latest.txt: {:#?}",
        host.requests()
    );
}

#[test]
fn a_redirect_off_https_while_resolving_latest_is_refused_by_name() {
    let release = Release::staged();
    let tag = format!("v{}", release.version);
    release.stage(&tag);
    let (ok, out) = release.sign();
    assert!(ok, "{out}");
    let host = release_host::ReleaseHost::serve(&release.root.join("github"));
    host.attach(&release.root.join("dist/publish").join(&tag));
    host.latest_is(&release.version);
    host.redirects_off_https(true);
    let driver = format!(
        "RESOLUTE_INSTALL_SOURCED=1 . '{}'\nresolve_version\n",
        release.root.join("install/install.sh").display()
    );
    let mut command = Command::new("sh");
    command.arg("-c").arg(&driver).env("RESOLUTE_BASE_URL", host.base_url());
    host.trusted_by(&mut command);
    let (ok, out) = run(&mut command);
    assert!(!ok, "latest was resolved through a redirect off HTTPS: {out}");
    assert!(
        out.contains(&format!("was redirected to {}/objects/{tag}/latest.txt, which is not HTTPS", host.plain_origin())),
        "resolving latest through a redirect off HTTPS does not name the address it would not follow: {out}"
    );
    assert!(!host.served_plain(), "latest.txt was read over plain http: {:#?}", host.requests());
}

#[test]
fn a_release_whose_latest_would_name_nothing_signed_writes_no_latest_and_says_so() {
    let release = Release::staged();
    std::fs::write(release.named("latest.txt"), "0.0.1\n").expect("a latest.txt from an earlier run");
    release.stage_named(&format!("resolute-v{}-aarch64-linux-musl", release.version));
    let (ok, out) = release.sign();
    assert!(ok, "the control failed: the aarch64 artifact of this version was not signed: {out}");
    assert!(
        out.contains("would find nothing to download"),
        "latest.txt would name a version no signed artifact carries and the signer said nothing:\n{out}"
    );
    assert!(
        !release.named("latest.txt").exists(),
        "a latest.txt was left in the release that sends every installer resolving latest to an artifact that is not there"
    );
    assert!(
        !release.root.join("dist/publish").join(format!("v{}", release.version)).join("latest.txt").exists(),
        "a latest.txt was left among the release's assets that sends every installer resolving latest to an artifact that is not there"
    );
    assert!(
        out.contains("pre-release") && out.contains("Set as the latest release"),
        "the signer does not say to keep this release from becoming the latest one, whose latest.txt every installer reads:\n{out}"
    );
}

#[test]
fn an_artifact_of_another_version_is_not_signed_into_this_release() {
    let release = Release::staged();
    release.stage(&format!("v{}", release.version));
    release.stage("v0.0.1");
    let (ok, out) = release.sign();
    assert!(!ok, "an earlier version's artifact left in dist was signed and would be published with this release:\n{out}");
    assert!(out.contains("resolute-v0.0.1-x86_64-linux-musl") && out.contains("not an artifact of"), "{out}");
}

#[test]
fn a_binary_built_without_the_key_signing_it_is_not_signed() {
    let release = Release::staged();
    let tag = format!("v{}", release.version);
    release.stage_built_with(&format!("resolute-{tag}-x86_64-linux-musl"), "");
    let (ok, out) = release.sign();
    assert!(!ok, "a binary that does not carry the signing key was signed, and would say it cannot verify itself once installed:\n{out}");
    assert!(out.contains("was not built with the key signing it"), "{out}");
    assert!(
        !release.named("latest.txt").exists(),
        "latest.txt was written for a release the signer refused"
    );
}

#[test]
fn an_artifact_that_changed_after_its_build_is_not_signed() {
    let release = Release::staged();
    let tag = format!("v{}", release.version);
    release.stage(&tag);
    std::fs::write(release.artifact(&tag), "#!/bin/sh\necho changed\n").expect("a change after the build");
    let (ok, out) = release.sign();
    assert!(!ok, "an artifact that no longer matches the checksum its build wrote was signed:\n{out}");
    assert!(out.contains("changed after the build"), "{out}");
    assert!(
        !PathBuf::from(format!("{}.minisig", release.artifact(&tag).display())).exists(),
        "a signature was written for an artifact that changed after its build"
    );
}

#[test]
fn an_artifact_with_no_build_checksum_is_not_signed() {
    let release = Release::staged();
    let tag = format!("v{}", release.version);
    std::fs::write(release.artifact(&tag), "#!/bin/sh\necho resolute\n").expect("a file dropped into dist");
    let (ok, out) = release.sign();
    assert!(!ok, "a file with no checksum from the build was signed:\n{out}");
    assert!(out.contains("has no checksum beside it"), "{out}");
}

fn placing(verified: &str) -> (bool, String, String, Vec<String>) {
    let dir = resolute::storage::scratch::root().join(format!(
        "place-binary-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("a bin directory");
    let previous = bin.join("resolute");
    std::fs::write(&previous, "#!/bin/sh\necho 'resolute previous'\n").expect("a previous binary");
    let offered = dir.join("offered");
    std::fs::write(&offered, verified).expect("an offered binary");
    for file in [&previous, &offered] {
        let mut mode = std::fs::metadata(file).expect("metadata").permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut mode, 0o755);
        std::fs::set_permissions(file, mode).expect("executable");
    }
    let driver = format!(
        "RESOLUTE_INSTALL_SOURCED=1 . '{}'\nplace_binary '{}' '{}' v9.9.9 \"$(sha256sum '{}' | cut -d' ' -f1)\"\n",
        crate_root().join("install/install.sh").display(),
        offered.display(),
        previous.display(),
        offered.display()
    );
    let (ok, out) = run(Command::new("sh").arg("-c").arg(&driver).env("RESOLUTE_BASE_URL", "https://release.example.com"));
    let installed = run(&mut Command::new(&previous)).1.trim().to_string();
    let leftovers: Vec<String> = std::fs::read_dir(&bin)
        .expect("bin listing")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    let _ = std::fs::remove_dir_all(&dir);
    (ok, out, installed, leftovers)
}

#[test]
fn a_binary_that_does_not_run_replaces_nothing() {
    let (ok, out, installed, leftovers) = placing("#!/bin/sh\nexit 1\n");
    assert!(!ok, "a binary that cannot run was installed: {out}");
    assert!(out.contains("does not run on this machine") && out.contains("Nothing was replaced"), "{out}");
    assert_eq!(installed, "resolute previous", "the previous binary was replaced by one that does not run");
    assert_eq!(leftovers, vec!["resolute".to_string()], "a staged copy was left beside the binary");
}

#[test]
fn a_binary_that_is_not_resolute_replaces_nothing() {
    let (ok, out, installed, leftovers) = placing("#!/bin/sh\necho 'something else 1.0'\n");
    assert!(!ok, "{out}");
    assert!(out.contains("not Resolute naming itself"), "{out}");
    assert_eq!(installed, "resolute previous");
    assert_eq!(leftovers, vec!["resolute".to_string()]);
}

#[test]
fn control_a_binary_that_runs_and_names_itself_is_placed_with_nothing_left_beside_it() {
    let (ok, out, installed, leftovers) = placing("#!/bin/sh\necho 'resolute 9.9.9'\n");
    assert!(ok, "{out}");
    assert_eq!(installed, "resolute 9.9.9");
    assert_eq!(leftovers, vec!["resolute".to_string()]);
}

#[test]
fn a_binary_of_another_version_than_the_one_resolved_replaces_nothing() {
    let (ok, out, installed, leftovers) = placing("#!/bin/sh\necho 'resolute 9.9.8'\n");
    assert!(!ok, "a binary saying it is 9.9.8 was installed where 9.9.9 was resolved: {out}");
    assert!(out.contains("'resolute 9.9.8'") && out.contains("9.9.9") && out.contains("Nothing was replaced"), "{out}");
    assert_eq!(installed, "resolute previous", "the previous binary was replaced by another version");
    assert_eq!(leftovers, vec!["resolute".to_string()], "a staged copy was left beside the binary");
}

#[test]
fn control_the_packages_of_this_version_are_signed_with_it() {
    let release = Release::staged();
    let package = release.version.to_lowercase().replace('-', ".");
    let rpm = release.version.replace('-', ".");
    release.stage(&format!("v{}", release.version));
    release.stage_named(&format!("resolute_{package}-1_amd64.deb"));
    release.stage_named(&format!("resolute-{rpm}-1.x86_64.rpm"));
    let (ok, out) = release.sign();
    assert!(ok, "this version's packages were refused: {out}");
    for name in [format!("resolute_{package}-1_amd64.deb"), format!("resolute-{rpm}-1.x86_64.rpm")] {
        assert!(
            PathBuf::from(format!("{}.minisig", release.named(&name).display())).exists(),
            "{name} was not signed: {out}"
        );
    }
}

#[test]
fn the_source_archive_the_release_build_writes_is_signed_with_it() {
    let mut release = Release::staged();
    release.version = "9.9.9-RC1".to_string();
    std::fs::write(release.root.join("VERSION"), "9.9.9-RC1\n").expect("a prerelease version");
    let archive = format!("resolute-{}-source.tar.gz", release.version);
    let build = std::fs::read_to_string(crate_root().join("ops/build-release.sh")).expect("the release build");
    assert!(
        build.contains("SOURCE_ARCHIVE=\"resolute-$(cat \"$CRATE/VERSION\")-source.tar.gz\""),
        "the control failed: the release build no longer names its source archive the way this row stages it"
    );
    release.stage(&format!("v{}", release.version));
    release.stage_named(&archive);
    let (ok, out) = release.sign();
    assert!(ok, "the source archive the release build wrote was refused: {out}");
    assert!(
        PathBuf::from(format!("{}.minisig", release.named(&archive).display())).exists(),
        "{archive} was not signed: {out}"
    );
}
