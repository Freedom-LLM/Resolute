#[path = "common/enforcement.rs"]
mod enforcement;

#[path = "common/reads.rs"]
mod reads;

#[path = "common/release_host.rs"]
mod release_host;

#[path = "common/containers.rs"]
mod containers;

use std::path::{Path, PathBuf};
use std::process::Command;

const DEBIAN_IMAGE: &str = "docker.io/library/debian:stable-slim";
const RPM_IMAGE: &str = "docker.io/library/fedora:latest";

fn dist_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("dist")
}

fn artifact(suffix: &str) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = reads::absent_or_list(&dist_dir())
        .into_iter()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .is_some_and(|n| n.to_string_lossy().ends_with(suffix))
        })
        .collect();
    found.sort();
    assert!(
        found.len() <= 1,
        "dist holds {} files ending {suffix}: {found:?}. Two releases in one \
         directory is how the wrong one gets signed.",
        found.len()
    );
    found.pop()
}

fn released_binary() -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = reads::absent_or_list(&dist_dir())
        .into_iter()
        .map(|e| e.path())
        .filter(|p| {
            let name = p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            p.is_file()
                && name.starts_with("resolute-v")
                && !name.ends_with(".sha256")
                && !name.ends_with(".minisig")
                && !name.ends_with(".rpm")
        })
        .collect();
    found.sort();
    found.pop()
}

fn container_runtime() -> Result<PathBuf, containers::Unanswered> {
    static CHOSEN: std::sync::OnceLock<Result<PathBuf, containers::Unanswered>> = std::sync::OnceLock::new();
    CHOSEN
        .get_or_init(|| containers::a_runtime_that_runs_an_image(DEBIAN_IMAGE, containers::A_PROBE_ANSWERS_WITHIN))
        .clone()
}

fn in_container(half: &str, image: &str, script: &str) -> Option<String> {
    let runtime = match container_runtime() {
        Ok(runtime) => runtime,
        Err(unanswered) if unanswered.timed_out => {
            enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, half, &unanswered.why, "this gate on a host with podman that answers");
            return None;
        }
        Err(unanswered) => panic!(
            "{}, and a release package exists in dist. A package that has not been installed and read back on a receiving system has not been checked: the tool that built it cannot see what the receiving machine's policy does to it.",
            unanswered.why
        ),
    };
    let mount = format!("{}:/pkg:ro", dist_dir().display());
    let answered = match containers::bounded(Command::new(&runtime).args(["run", "--rm", "-v", &mount, image, "sh", "-c", script]), containers::A_STEP_ANSWERS_WITHIN) {
        Ok(answered) => answered,
        Err(why) => {
            enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, half, &why, "this gate on a host with podman that answers");
            return None;
        }
    };
    assert!(answered.ok, "the install run in {image} failed:\n{}", answered.said);
    Some(answered.said)
}

fn field<'a>(output: &'a str, key: &str) -> &'a str {
    let prefix = format!("{key}=");
    output
        .lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("the container reported no {key}. Its output was:\n{output}"))
        .trim()
}

fn assert_verified(said: &str) {
    let key = said.strip_prefix("Signature verified. Signing key: ").unwrap_or_default();
    assert!(
        !key.is_empty() && !key.contains(char::is_whitespace),
        "the installed binary cannot verify itself: the package did not install the signature published beside it, or the verify line no longer names the key it verified with: {said:?}"
    );
}

fn sha256_of(path: &Path) -> String {
    let out = Command::new("sha256sum")
        .arg(path)
        .output()
        .expect("sha256sum did not run");
    assert!(
        out.status.success(),
        "sha256sum failed for {}",
        path.display()
    );
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .expect("a digest")
        .to_string()
}

#[test]
fn every_package_carries_the_released_binary() {
    let Some(released) = released_binary() else {
        enforcement::may_stand_down(
            enforcement::REQUIRE_PACKAGES,
            "the binary each package carries",
            "dist holds no released binary",
            "crates/resolute/ops/build-release.sh and then this gate again",
        );
        return;
    };
    let expected = sha256_of(&released);

    for path in std::fs::read_dir(dist_dir())
        .expect("dist reads")
        .flatten()
        .map(|e| e.path())
        .filter(|entry| entry.is_file())
    {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        if name.ends_with(".sha256")
            || name.ends_with(".minisig")
            || name == "install.sh"
            || name == "latest.txt"
        {
            continue;
        }
        let checksum = path.with_file_name(format!("{name}.sha256"));
        assert!(
            checksum.is_file(),
            "{name} has no checksum beside it. Every artifact gets one when it \
             is built, so that an unsigned directory is visibly incomplete \
             rather than visibly wrong."
        );
        let text = std::fs::read_to_string(&checksum).expect("the checksum file reads");
        assert!(
            text.contains(&sha256_of(&path)),
            "{name}.sha256 does not describe {name}. The artifact was rebuilt \
             and its checksum was not, so an operator verifying it gets a \
             mismatch on a file nobody tampered with."
        );
        assert!(
            !text.contains('/'),
            "{name}.sha256 names a path. It must carry a bare filename, so it \
             verifies from the directory it lives in and says nothing about the \
             machine that made it: {text}"
        );
    }

    match artifact(".deb") {
        Some(deb) => assert_eq!(
            payload_digest_deb(&deb),
            expected,
            "the .deb payload is not the released binary"
        ),
        None => enforcement::may_stand_down(
            enforcement::REQUIRE_PACKAGES,
            "the binary the .deb carries",
            "dist holds a released binary and no deb",
            "crates/resolute/ops/build-release.sh and then this gate again",
        ),
    }
    match artifact(".rpm") {
        Some(rpm) => assert_eq!(
            payload_digest_rpm(&rpm),
            expected,
            "the .rpm payload is not the released binary. The packager \
             post-processed it — define __os_install_post to nothing."
        ),
        None => enforcement::may_stand_down(
            enforcement::REQUIRE_PACKAGES,
            "the binary the .rpm carries",
            "dist holds a released binary and no rpm",
            "crates/resolute/ops/build-release.sh and then this gate again",
        ),
    }
}

fn payload_digest_deb(deb: &Path) -> String {
    piped_digest(
        Command::new("dpkg-deb").args(["--fsys-tarfile", &deb.to_string_lossy()]),
        Command::new("tar").args(["-xO", "./usr/bin/resolute"]),
        deb,
    )
}

fn payload_digest_rpm(rpm: &Path) -> String {
    piped_digest(
        Command::new("rpm2cpio").arg(rpm),
        Command::new("cpio").args(["-i", "--to-stdout", "./usr/bin/resolute"]),
        rpm,
    )
}

fn piped_digest(first: &mut Command, second: &mut Command, label: &Path) -> String {
    let unpacked = first.output().expect("the unpacker did not run");
    assert!(
        !unpacked.stdout.is_empty(),
        "unpacking {} produced nothing",
        label.display()
    );
    let dir = resolute::storage::scratch::root().join(format!(
        "resolute-payload-{}",
        label.file_name().unwrap_or_default().to_string_lossy()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temporary directory");
    let archive = dir.join("payload.tar");
    std::fs::write(&archive, &unpacked.stdout).expect("the payload is written");

    let out = second
        .current_dir(&dir)
        .stdin(std::fs::File::open(&archive).expect("the payload reads back"))
        .output()
        .expect("the extractor did not run");
    let binary = dir.join("resolute");
    std::fs::write(&binary, &out.stdout).expect("the extracted binary is written");
    assert!(
        !out.stdout.is_empty(),
        "no /usr/bin/resolute came out of {}",
        label.display()
    );
    let digest = sha256_of(&binary);
    let _ = std::fs::remove_dir_all(&dir);
    digest
}

#[test]
fn the_deb_installs_as_root_and_its_obligations_survive_the_policy() {
    let Some(deb) = artifact(".deb") else {
        enforcement::may_stand_down(
            enforcement::REQUIRE_PACKAGES,
            "the deb installed as root and read back",
            "dist holds no deb",
            "crates/resolute/ops/build-release.sh and then this gate again",
        );
        return;
    };
    let name = deb
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let script = format!(
        r#"
set -e
dpkg -i /pkg/{name} >/dev/null
set +e
echo "VERIFY=$(resolute version --verify 2>&1 | grep -E 'Signature verified|signature|Signature' | tail -1)"
echo "BINARY=$(command -v resolute || echo none)"
echo "VERSION=$(resolute --version 2>&1 | head -1)"
echo "BINARY_SHA=$(sha256sum /usr/bin/resolute | cut -d' ' -f1)"
echo "COPYRIGHT=$([ -f /usr/share/doc/resolute/copyright ] && echo present || echo absent)"
echo "NOTICES_BESIDE=$([ -f /usr/share/doc/resolute/THIRD-PARTY-LICENSES ] && echo present || echo absent)"
echo "COPYRIGHT_HAS_GRANT=$(grep -c 'GNU AFFERO GENERAL PUBLIC LICENSE' /usr/share/doc/resolute/copyright 2>/dev/null || echo 0)"
echo "COPYRIGHT_HAS_NOTICES=$(grep -c 'THIRD-PARTY LICENSES' /usr/share/doc/resolute/copyright 2>/dev/null || echo 0)"
echo "COPYRIGHT_BYTES=$(wc -c < /usr/share/doc/resolute/copyright 2>/dev/null || echo 0)"
echo "SERVICE=$([ -f /usr/lib/systemd/user/resolute.service ] && echo present || echo absent)"
echo "SOCKET=$([ -f /usr/lib/systemd/user/resolute.socket ] && echo present || echo absent)"
echo "POLICY_DROPS_DOCS=$(grep -rh 'path-exclude /usr/share/doc/' /etc/dpkg/dpkg.cfg.d/ 2>/dev/null | wc -l)"
echo "POLICY_KEEPS_COPYRIGHT=$(grep -rh 'path-include /usr/share/doc/\*/copyright' /etc/dpkg/dpkg.cfg.d/ 2>/dev/null | wc -l)"
echo "NEVER=$([ -f /usr/bin/resolute-this-was-never-installed ] && echo present || echo absent)"
dpkg -r resolute >/dev/null 2>&1
echo "AFTER_REMOVE=$([ -f /usr/bin/resolute ] && echo present || echo absent)"
"#
    );
    let Some(out) = in_container("the deb installed as root and read back", DEBIAN_IMAGE, &script) else { return };

    assert_eq!(field(&out, "BINARY"), "/usr/bin/resolute");
    assert!(
        field(&out, "VERSION").starts_with("resolute "),
        "the installed binary did not run: {:?}",
        field(&out, "VERSION")
    );
    assert_eq!(
        field(&out, "BINARY_SHA"),
        sha256_of(&released_binary().expect("a released binary beside the package")),
        "the binary the .deb installed is not the released artifact"
    );

    assert!(
        field(&out, "POLICY_DROPS_DOCS").parse::<u32>().unwrap_or(0) > 0,
        "this image carries no documentation exclusion policy, so installing \
         into it does not exercise the failure this gate exists for. Either the \
         image changed or the policy moved."
    );
    assert!(
        field(&out, "POLICY_KEEPS_COPYRIGHT")
            .parse::<u32>()
            .unwrap_or(0)
            > 0,
        "this image drops the documentation directory and does not carve out \
         the copyright file, so there is nowhere for the notices to survive. \
         The packaging strategy is built on that carve-out existing."
    );
    assert_eq!(
        field(&out, "NOTICES_BESIDE"),
        "absent",
        "the separate notices file survived, so the exclusion policy is not in \
         force here and the assertion below proves nothing"
    );
    assert_eq!(
        field(&out, "COPYRIGHT"),
        "present",
        "the one file the policy keeps was not installed"
    );
    assert_ne!(
        field(&out, "COPYRIGHT_HAS_GRANT"),
        "0",
        "the installed copyright file does not carry the license grant"
    );
    assert_ne!(
        field(&out, "COPYRIGHT_HAS_NOTICES"),
        "0",
        "the installed copyright file does not carry the third-party notices. \
         The payload has them and the installed system does not — which is the \
         exact failure a readback with the building tool cannot see."
    );

    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let grant = std::fs::metadata(crate_dir.join("LICENSE"))
        .expect("the license is in the crate")
        .len();
    let notices = std::fs::metadata(crate_dir.join("THIRD-PARTY-LICENSES"))
        .expect("the notices are in the crate")
        .len();
    let installed: u64 = field(&out, "COPYRIGHT_BYTES").parse().unwrap_or(0);
    assert!(
        installed >= grant + notices,
        "the installed copyright file is {installed} bytes and the license plus \
         the notices come to {}. Something was truncated or left out on the way \
         through the packager.",
        grant + notices
    );

    assert_verified(field(&out, "VERIFY"));
    assert_eq!(field(&out, "SERVICE"), "present");
    assert_eq!(field(&out, "SOCKET"), "present");
    assert_eq!(
        field(&out, "NEVER"),
        "absent",
        "a file that was never installed was reported present, so every \
         presence check in this run means nothing"
    );
    assert_eq!(
        field(&out, "AFTER_REMOVE"),
        "absent",
        "removing the package left the binary behind"
    );
}

#[test]
fn the_rpm_installs_as_root_and_its_obligations_survive() {
    let Some(rpm) = artifact(".rpm") else {
        enforcement::may_stand_down(
            enforcement::REQUIRE_PACKAGES,
            "the rpm installed as root and read back",
            "dist holds no rpm",
            "crates/resolute/ops/build-release.sh and then this gate again",
        );
        return;
    };
    let name = rpm
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let script = format!(
        r#"
set -e
rpm --define '_pkgverify_level digest' -i /pkg/{name} >/dev/null
set +e
echo "VERIFY=$(resolute version --verify 2>&1 | grep -E 'Signature verified|signature|Signature' | tail -1)"
echo "BINARY=$(command -v resolute || echo none)"
echo "VERSION=$(resolute --version 2>&1 | head -1)"
echo "BINARY_SHA=$(sha256sum /usr/bin/resolute | cut -d' ' -f1)"
echo "LICENSE=$([ -f /usr/share/licenses/resolute/LICENSE ] && echo present || echo absent)"
echo "NOTICES=$([ -f /usr/share/licenses/resolute/THIRD-PARTY-LICENSES ] && echo present || echo absent)"
echo "SERVICE=$([ -f /usr/lib/systemd/user/resolute.service ] && echo present || echo absent)"
echo "SOCKET=$([ -f /usr/lib/systemd/user/resolute.socket ] && echo present || echo absent)"
echo "NEVER=$([ -f /usr/bin/resolute-this-was-never-installed ] && echo present || echo absent)"
echo "FILES=$(rpm -ql resolute | tr '\n' ' ')"
rpm -e resolute >/dev/null 2>&1
echo "AFTER_REMOVE=$([ -f /usr/bin/resolute ] && echo present || echo absent)"
"#
    );
    let Some(out) = in_container("the rpm installed as root and read back", RPM_IMAGE, &script) else { return };

    assert!(
        field(&out, "BINARY").ends_with("/resolute"),
        "the binary is not on PATH after install: {:?}",
        field(&out, "BINARY")
    );
    assert!(field(&out, "VERSION").starts_with("resolute "));
    assert_eq!(
        field(&out, "BINARY_SHA"),
        sha256_of(&released_binary().expect("a released binary beside the package")),
        "the binary the .rpm installed is not the released artifact"
    );
    assert_eq!(field(&out, "LICENSE"), "present");
    assert_eq!(
        field(&out, "NOTICES"),
        "present",
        "the third-party notices did not land. They are marked as license \
         content precisely so that a documentation exclusion cannot drop them."
    );
    assert_verified(field(&out, "VERIFY"));
    assert_eq!(field(&out, "SERVICE"), "present");
    assert_eq!(field(&out, "SOCKET"), "present");
    assert_eq!(
        field(&out, "NEVER"),
        "absent",
        "a file that was never installed was reported present, so every \
         presence check in this run means nothing"
    );
    assert_eq!(
        field(&out, "AFTER_REMOVE"),
        "absent",
        "removing the package left the binary behind"
    );
}

#[test]
fn the_container_runtime_is_present_when_a_package_is() {
    if artifact(".deb").is_none() && artifact(".rpm").is_none() {
        enforcement::may_stand_down(
            enforcement::REQUIRE_PACKAGES,
            "a container runtime that can install a package",
            "dist holds no package to install",
            "crates/resolute/ops/build-release.sh and then this gate again",
        );
        return;
    }
    match container_runtime() {
        Ok(_) => {}
        Err(unanswered) if unanswered.timed_out => enforcement::may_stand_down(
            enforcement::REQUIRE_PACKAGES,
            "a container runtime that can install a package",
            &unanswered.why,
            "this gate on a host with podman that answers",
        ),
        Err(unanswered) => panic!(
            "a release package is in dist and {}. The tool that built a package cannot see what the receiving machine's policy does to it, so an uninstalled package has not been checked.",
            unanswered.why
        ),
    }
}

#[test]
fn the_deb_control_declares_every_field_debian_policy_requires() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let script = reads::must_read(&crate_dir.join("packaging/build-deb.sh"));
    let control = script
        .split_once("cat > \"$ROOT/DEBIAN/control\" <<EOF")
        .and_then(|(_, after)| after.split_once("\nEOF\n"))
        .map(|(block, _)| block)
        .expect(
            "the control file the packager writes could not be found, so nothing here \
             checks what a receiving machine is handed",
        );
    for field in [
        "Package:",
        "Version:",
        "Architecture:",
        "Maintainer:",
        "Description:",
    ] {
        assert!(
            control.lines().any(|line| line.starts_with(field)),
            "the control file omits `{field}`, which Debian policy requires. `dpkg-deb` \
             warns and builds anyway, so the package looks fine here and is refused by \
             the tools a distribution runs over it:\n{control}"
        );
    }
    let maintainer = control
        .lines()
        .find(|line| line.starts_with("Maintainer:"))
        .expect("the maintainer line");
    assert!(
        maintainer.contains('<') && maintainer.contains('@') && maintainer.contains('>'),
        "the maintainer is not the `Name <address>` form policy requires: {maintainer}"
    );
}

#[test]
fn the_release_guard_cannot_excuse_the_machine_it_runs_on() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let script = reads::must_read(&crate_dir.join("ops/build-release.sh"));
    let placeholders = script
        .split_once("grep -cvE \"/home/(")
        .and_then(|(_, after)| after.split_once(")/\""))
        .map(|(names, _)| names)
        .expect(
            "the list of example home names could not be found, so nothing here checks \
             what the release guard treats as an example rather than a machine",
        );
    let arm = script
        .split_once("case \"$_who\" in")
        .and_then(|(_, after)| after.split_once(";;"))
        .map(|(body, _)| body)
        .expect("the arm that refuses a build user");
    assert!(
        arm.contains("die "),
        "the guard names the build users it will not build as and then does not refuse \
         them, so a build by one of them carries on with every path naming this host \
         excused as an example"
    );
    assert!(
        script.contains("id -un"),
        "the guard excuses any path under {placeholders}, and never asks who is building. \
         A build by a user with one of those names would have every path naming this host \
         excused as an example"
    );
    let refused = script
        .split_once("case \"$_who\" in")
        .and_then(|(_, after)| after.split_once(')'))
        .map(|(names, _)| names.replace(char::is_whitespace, ""))
        .expect(
            "the guard does not refuse any build user by name, so the list of example \
             names has nothing holding it",
        );
    for name in placeholders.split('|') {
        assert!(
            refused.split('|').any(|held| held == name),
            "`{name}` is excused by the path check and is not refused as a build user, so \
             building as `{name}` hides exactly what the check exists to find. Refused: \
             {refused}"
        );
    }
}

#[test]
fn the_variable_the_release_procedure_types_is_the_one_this_gate_reads() {
    let procedure = reads::must_read(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("docs")
            .join("releasing.md"),
    );
    let typed = format!(
        "{}=1 cargo test --test package_install_gate",
        enforcement::REQUIRE_PACKAGES
    );
    assert!(
        procedure.contains(&typed),
        "the release procedure does not tell the operator to run `{typed}`, so the \
         install-and-read-back stands down on a release run and reports green"
    );
}

#[test]
fn every_package_reaches_a_stranger_from_the_latest_release_as_it_was_signed() {
    let version = reads::must_read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("VERSION")).trim().to_string();
    let assets = dist_dir().join("publish").join(format!("v{version}"));
    let packages: Vec<PathBuf> = [artifact(".deb"), artifact(".rpm")].into_iter().flatten().collect();
    if packages.is_empty() || !assets.is_dir() {
        enforcement::may_stand_down(
            enforcement::REQUIRE_PACKAGES,
            "the packages fetched from the latest release the way a stranger fetches them",
            "dist holds no package, or no dist/publish/v<version>/ laid out by ops/sign-release.sh",
            "crates/resolute/ops/build-release.sh, the packaging scripts and ops/sign-release.sh, then this gate again",
        );
        return;
    }
    let work = resolute::storage::scratch::root().join(format!("package-from-latest-{}", std::process::id()));
    let host = release_host::ReleaseHost::serve(&work.join("github"));
    host.attach(&assets);
    host.latest_is(&version);
    for package in packages {
        let name = package.file_name().unwrap_or_default().to_string_lossy().to_string();
        for suffix in ["", ".sha256", ".minisig"] {
            let asset = format!("{name}{suffix}");
            let landed = work.join(&asset);
            let mut command = Command::new("curl");
            command
                .args(["-fsSL", "--proto", "=https", "--proto-redir", "=https", "--max-redirs", "5", "--tlsv1.2", "-o"])
                .arg(&landed)
                .arg(format!("{}/latest/download/{asset}", host.base_url()));
            host.trusted_by(&mut command);
            let out = command.output().expect("curl runs");
            assert!(
                out.status.success(),
                "{asset} could not be fetched from the latest release: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(
                std::fs::read(&landed).expect("the fetched asset"),
                std::fs::read(dist_dir().join(&asset)).unwrap_or_else(|err| panic!("{asset} is not in dist: {err}")),
                "{asset} as a stranger fetches it from the latest release is not the file in dist"
            );
        }
    }
    drop(host);
    let _ = std::fs::remove_dir_all(&work);
}
