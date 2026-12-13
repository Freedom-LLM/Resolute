#[path = "common/enforcement.rs"]
mod enforcement;

#[path = "common/reads.rs"]
mod reads;

#[path = "common/containers.rs"]
mod containers;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const DEBIAN_IMAGE: &str = "docker.io/library/debian:stable-slim";
const RPM_IMAGE: &str = "docker.io/library/fedora:latest";
const MUSL: &str = "x86_64-unknown-linux-musl";

fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn run(command: &mut Command) -> (bool, String) {
    let output = command.stdin(Stdio::null()).output().expect("the command starts");
    let body = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    println!("exit: {:?}\n{body}", output.status.code());
    (output.status.success(), body)
}

fn on_path(tool: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {tool}")])
        .stdout(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn container_runtime() -> Result<PathBuf, String> {
    containers::a_runtime_that_runs_an_image(DEBIAN_IMAGE, containers::A_PROBE_ANSWERS_WITHIN).map_err(|unanswered| unanswered.why)
}

fn stand_down(why: &str) {
    enforcement::may_stand_down(
        enforcement::REQUIRE_PACKAGES,
        "a package installed on a receiving system verifying its own signature",
        why,
        "this gate on an x86-64 host with the musl target, minisign, dpkg-deb, rpmbuild and podman",
    );
}

struct Keyed {
    key: PathBuf,
    binary: PathBuf,
    verifier: PathBuf,
}

fn keyed_musl_binary() -> Keyed {
    let home = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("keyed-package-release");
    std::fs::create_dir_all(&home).expect("a directory for the keyed build");
    let key = home.join("test.key");
    let public = home.join("test.pub");
    if !key.is_file() || !public.is_file() {
        let _ = std::fs::remove_file(&key);
        let _ = std::fs::remove_file(&public);
        let (ok, out) = run(Command::new("minisign").args(["-G", "-W", "-s"]).arg(&key).arg("-p").arg(&public));
        assert!(ok, "the control failed: a signing key could not be generated: {out}");
    }
    let embedded = reads::must_read(&public).lines().nth(1).expect("the key line").trim().to_string();
    let target = home.join("target");
    let (ok, out) = run(Command::new(env!("CARGO"))
        .args(["build", "--locked", "--target", MUSL, "--bin", "resolute", "--bin", "resolute-release-verifier"])
        .current_dir(crate_root())
        .env("CARGO_TARGET_DIR", &target)
        .env("RESOLUTE_MINISIGN_PUBKEY", &embedded)
        .env("RESOLUTE_RELEASE_BASE_URL", "https://release.example.com"));
    assert!(ok, "the control failed: a keyed static binary could not be built: {out}");
    let binary = target.join(MUSL).join("debug/resolute");
    assert!(
        std::fs::read(&binary).expect("the keyed binary").windows(embedded.len()).any(|w| w == embedded.as_bytes()),
        "the control failed: the binary does not carry the key it was built with"
    );
    let verifier = target.join(MUSL).join("debug/resolute-release-verifier");
    assert!(verifier.is_file(), "the trusted verifier was not built alongside the fixture binary");
    Keyed { key, binary, verifier }
}

fn documented_order() -> Vec<String> {
    let releasing = reads::must_read(&crate_root().join("docs/releasing.md"));
    let block = releasing
        .split_once("## The short version")
        .and_then(|(_, after)| after.split_once("```sh\n"))
        .and_then(|(_, after)| after.split_once("```"))
        .map(|(block, _)| block.to_string())
        .expect("docs/releasing.md has a short version of the release, in a sh block");
    block
        .lines()
        .map(|line| line.split('#').next().unwrap_or_default().trim().to_string())
        .filter(|line| !line.is_empty() && !line.starts_with("cd "))
        .collect()
}

fn staged_release(keyed: &Keyed, tag: &str) -> PathBuf {
    let root = resolute::storage::scratch::root().join(format!("package-verifies-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for file in [
        "packaging/build-deb.sh",
        "packaging/build-rpm.sh",
        "packaging/artifact.sh",
        "packaging/readback.sh",
        "packaging/stop-daemons.sh",
        "packaging/data-root.sh",
        "packaging/user-units.sh",
        "packaging/systemd/resolute.service",
        "packaging/systemd/resolute.socket",
        "packaging/apparmor/resolute",
        "packaging/apparmor/manage.sh",
        "ops/sign-release.sh",
        "install/install.sh",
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
    let artifact = format!("resolute-v{version}-x86_64-linux-musl");
    std::fs::copy(&keyed.binary, dist.join(&artifact)).expect("the artifact");
    let (ok, out) = run(Command::new("sh").arg("-c").arg(format!("sha256sum '{artifact}' > '{artifact}.sha256'")).current_dir(&dist));
    assert!(ok, "the control failed: the build's checksum could not be written: {out}");
    root
}

fn installed_answer(runtime: &Path, image: &str, dist: &Path, suffix: &str, install: &str) -> Option<String> {
    let package = reads::absent_or_list(dist)
        .into_iter()
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .find(|name| name.ends_with(suffix))
        .unwrap_or_else(|| panic!("the documented release order left no {suffix} in dist"));
    let answered = match containers::bounded(
        Command::new(runtime).args([
            "run",
            "--rm",
            "-v",
            &format!("{}:/pkg:ro", dist.display()),
            image,
            "sh",
            "-c",
            &format!("{install} /pkg/{package} >/dev/null && echo \"BESIDE=$(ls /usr/bin/resolute.minisig 2>&1)\" && resolute version --verify 2>&1; true"),
        ]),
        containers::A_STEP_ANSWERS_WITHIN,
    ) {
        Ok(answered) => answered,
        Err(why) => {
            stand_down(&why);
            return None;
        }
    };
    println!("{}", answered.said);
    assert!(answered.ok, "the control failed: {package} could not be installed in {image}: {}", answered.said);
    Some(answered.said)
}

#[test]
fn a_package_made_in_the_documented_order_installs_a_binary_that_verifies_itself() {
    if std::env::consts::ARCH != "x86_64" {
        return stand_down("this host is not x86-64, and the release's required artifact is");
    }
    let installed = Command::new("rustup").args(["target", "list", "--installed"]).output();
    if !installed.map(|out| String::from_utf8_lossy(&out.stdout).lines().any(|line| line.trim() == MUSL)).unwrap_or(false) {
        return stand_down("the musl target is not installed, so no static binary can be built to install elsewhere");
    }
    for tool in ["minisign", "dpkg-deb", "rpmbuild", "rpm2cpio", "cpio"] {
        if !on_path(tool) {
            return stand_down(&format!("{tool} is not on this host"));
        }
    }
    let runtime = match container_runtime() {
        Ok(runtime) => runtime,
        Err(why) => return stand_down(&why),
    };

    let keyed = keyed_musl_binary();
    let root = staged_release(&keyed, "ordered");
    let order = documented_order();
    assert!(
        order.iter().any(|line| line.contains("build-deb.sh")) && order.iter().any(|line| line.contains("sign-release.sh")),
        "the control failed: the documented order names no packaging or no signing: {order:?}"
    );
    assert!(
        order.iter().any(|line| line.starts_with("git push origin v")) && order.iter().any(|line| line.contains("ops/publish-release.sh")),
        "the control failed: the documented order no longer ends with the tag push and the publish, which a_release_is_published_as_its_tag_and_assets_gate measures against the stand-in: {order:?}"
    );
    for line in artifact_steps(&order) {
        let (ok, out) = run(Command::new("sh")
            .arg("-c")
            .arg(line)
            .current_dir(&root)
            .env("RESOLUTE_SECRET_KEY", &keyed.key)
            .env("RESOLUTE_PACKAGE_VERIFIER", &keyed.verifier)
            .env("RESOLUTE_HOME", root.join("operator"))
            .env("RESOLUTE_MINISIGN_PUBKEY", reads::must_read(&keyed.key.with_extension("pub")).lines().nth(1).expect("the key line").trim())
            .env("RESOLUTE_RELEASE_BASE_URL", "https://release.example.com"));
        assert!(ok, "`{line}`, a step of the documented release, failed:\n{out}");
    }

    let dist = root.join("dist");
    let Some(deb) = installed_answer(&runtime, DEBIAN_IMAGE, &dist, ".deb", "dpkg -i") else { return };
    let Some(rpm) = installed_answer(&runtime, RPM_IMAGE, &dist, ".rpm", "rpm --define '_pkgverify_level digest' -i") else { return };
    let _ = std::fs::remove_dir_all(&root);

    assert!(
        deb.contains("Signature verified."),
        "a .deb made in the documented release order installs a binary that cannot verify itself:\n{deb}"
    );
    assert!(
        rpm.contains("Signature verified."),
        "an .rpm made in the documented release order installs a binary that cannot verify itself:\n{rpm}"
    );
}

fn manual_steps(version: &str, public: &str, bin: &Path) -> Vec<String> {
    let install = reads::must_read(&crate_root().join("docs/install.md"));
    let section = install
        .split_once("## 3. Manual binary")
        .map(|(_, after)| after.split("\n## ").next().unwrap_or_default().to_string())
        .expect("docs/install.md has a manual binary section");
    section
        .split("```sh\n")
        .skip(1)
        .filter_map(|block| block.split_once("```").map(|(body, _)| body.to_string()))
        .flat_map(|block| block.lines().map(str::to_string).collect::<Vec<_>>())
        .map(|line| line.split('#').next().unwrap_or_default().trim().to_string())
        .filter(|line| line.contains("resolute-v<version>"))
        .map(|line| {
            line.replace("<version>", version)
                .replace("<trusted release public key>", public)
                .replace("~/.local/bin", &bin.display().to_string())
        })
        .collect()
}

#[test]
fn a_release_installed_by_hand_as_documented_verifies_itself() {
    if std::env::consts::ARCH != "x86_64" {
        return stand_down("this host is not x86-64, and the release's required artifact is");
    }
    let installed = Command::new("rustup").args(["target", "list", "--installed"]).output();
    if !installed.map(|out| String::from_utf8_lossy(&out.stdout).lines().any(|line| line.trim() == MUSL)).unwrap_or(false) {
        return stand_down("the musl target is not installed, so no static binary can be built");
    }
    if !on_path("minisign") {
        return stand_down("minisign is not on this host");
    }
    let keyed = keyed_musl_binary();
    let root = staged_release(&keyed, "by-hand");
    let (ok, out) = run(Command::new("sh")
        .arg(root.join("ops/sign-release.sh"))
        .current_dir(&root)
        .env("RESOLUTE_SECRET_KEY", &keyed.key)
        .env("RESOLUTE_RELEASE_BASE_URL", "https://release.example.com"));
    assert!(ok, "the control failed: the staged release did not sign: {out}");
    let version = reads::must_read(&root.join("VERSION")).trim().to_string();
    let public = reads::must_read(&keyed.key.with_extension("pub")).lines().nth(1).expect("the key line").trim().to_string();
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).expect("a bin directory");
    let steps = manual_steps(&version, &public, &bin);
    assert!(
        steps.iter().any(|step| step.starts_with("minisign -V")),
        "the control failed: the manual section no longer shows how to verify a download: {steps:?}"
    );
    for step in &steps {
        let (ok, out) = run(Command::new("sh").arg("-c").arg(step).current_dir(root.join("dist")));
        assert!(ok, "`{step}`, a step of the documented manual install, failed:\n{out}");
    }
    let installed = bin.join("resolute");
    let answer = if installed.is_file() {
        run(Command::new(&installed).args(["version", "--verify"]).env("RESOLUTE_HOME", root.join("operator"))).1
    } else {
        format!("no step of the documented manual install puts the binary at {}: {steps:?}", installed.display())
    };
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        answer.contains("Signature verified."),
        "a release downloaded, verified and installed by hand as docs/install.md says cannot verify itself afterwards:\n{answer}"
    );
}

fn artifact_steps(order: &[String]) -> Vec<&String> {
    order.iter().filter(|line| !line.contains("build-release.sh") && !line.starts_with("cargo build --bin resolute-release-verifier") && !line.starts_with("git push origin v") && !line.contains("ops/publish-release.sh")).collect()
}

#[test]
fn recipe_substitutes_the_quoted_public_key() {
    let steps = manual_steps("1.2.3", "test-key", Path::new("/fixture/bin"));
    assert!(steps.iter().any(|line| line.contains("-P 'test-key'")));
    assert!(steps.iter().all(|line| !line.contains("<trusted release public key>")));
}

#[test]
fn recipe_builds_are_not_replayed_in_the_artifact_fixture() {
    let order = documented_order();
    let helper = order.iter().position(|line| line.starts_with("cargo build --bin resolute-release-verifier")).expect("the recipe prepares the trusted verifier");
    let package = order.iter().position(|line| line.contains("packaging/build-deb.sh")).expect("the recipe makes a package");
    assert!(helper < package);
    assert!(artifact_steps(&order).iter().all(|line| !line.starts_with("cargo build")), "a source build was replayed in the artifact-only fixture");
}
