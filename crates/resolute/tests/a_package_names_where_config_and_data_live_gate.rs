#[path = "common/enforcement.rs"]
mod enforcement;

#[path = "common/containers.rs"]
mod containers;

#[path = "common/reads.rs"]
mod reads;
#[path = "common/release_key.rs"]
mod release_key;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const DEBIAN_IMAGE: &str = "docker.io/library/debian:stable-slim";
const RPM_IMAGE: &str = "docker.io/library/fedora:latest";
const DATA_ROOT: &str = "/srv/resolute-data";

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
    Command::new("sh").args(["-c", &format!("command -v {tool}")]).stdout(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

fn container_runtime() -> Result<PathBuf, String> {
    containers::a_runtime_that_runs_an_image(DEBIAN_IMAGE, containers::A_PROBE_ANSWERS_WITHIN).map_err(|unanswered| unanswered.why)
}

fn staged_packages() -> PathBuf {
    let root = resolute::storage::scratch::root().join(format!("package-names-home-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for file in reads::absent_or_list(&crate_root().join("packaging"))
        .into_iter()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .map(|path| format!("packaging/{}", path.file_name().expect("a name").to_string_lossy()))
        .chain(["packaging/systemd/resolute.service", "packaging/systemd/resolute.socket", "packaging/apparmor/resolute", "packaging/apparmor/manage.sh", "LICENSE", "THIRD-PARTY-LICENSES", "VERSION"].map(String::from))
    {
        let to = root.join(&file);
        std::fs::create_dir_all(to.parent().expect("a parent")).expect("a directory");
        std::fs::copy(crate_root().join(&file), &to).expect("a copy");
    }
    let version = reads::must_read(&root.join("VERSION")).trim().to_string();
    let dist = root.join("dist");
    std::fs::create_dir_all(&dist).expect("dist");
    let artifact = format!("resolute-v{version}-x86_64-linux-musl");
    std::fs::write(dist.join(&artifact), "#!/bin/sh\necho built\n").expect("an artifact");
    let key = release_key::signed_by_a_test_key(&dist.join(&artifact), "staged");
    let (ok, out) = run(Command::new("sh").arg("-c").arg(format!("sha256sum '{artifact}' > '{artifact}.sha256'")).current_dir(&dist));
    assert!(ok, "the control failed: {out}");
    for (script, arch) in [("build-deb.sh", "amd64"), ("build-rpm.sh", "x86_64")] {
        let (ok, out) = run(Command::new("sh").arg(root.join("packaging").join(script)).arg(arch).env("RESOLUTE_BUILD_HOST", "packager").env("RESOLUTE_MINISIGN_PUBKEY", &key));
        assert!(ok, "the control failed: {script} did not build: {out}");
    }
    root
}

fn package(dist: &Path, suffix: &str) -> String {
    reads::absent_or_list(dist)
        .into_iter()
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .find(|name| name.ends_with(suffix))
        .unwrap_or_else(|| panic!("no {suffix} was built"))
}

fn said_by_install_and_removal(runtime: &Path, image: &str, dist: &Path, install: &str, remove: &str, data_root: Option<&str>) -> Option<String> {
    let configure = data_root
        .map(|root| format!("mkdir -p /etc/resolute && printf 'data_root = \"{root}\"\\n' > /etc/resolute/config.toml && "))
        .unwrap_or_default();
    let answered = match containers::bounded(
        Command::new(runtime).args([
            "run",
            "--rm",
            "-v",
            &format!("{}:/pkg:ro", dist.display()),
            image,
            "sh",
            "-c",
            &format!("{configure}{install} && echo REMOVING && {remove}"),
        ]),
        containers::A_STEP_ANSWERS_WITHIN,
    ) {
        Ok(answered) => answered,
        Err(why) => {
            enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, "what a package says about where config and data live", &why, "this gate on a host with podman that answers");
            return None;
        }
    };
    println!("{}", answered.said);
    assert!(answered.ok, "the control failed: the package did not install and remove in {image}: {}", answered.said);
    Some(answered.said)
}

#[test]
fn the_package_scripts_name_the_data_root_the_system_configuration_names() {
    for tool in ["dpkg-deb", "rpmbuild", "rpm2cpio", "cpio"] {
        if !on_path(tool) {
            return enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, "what a package says about where config and data live", &format!("{tool} is not on this host"), "this gate on a host with dpkg-deb, rpmbuild and podman");
        }
    }
    let runtime = match container_runtime() {
        Ok(runtime) => runtime,
        Err(why) => return enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, "what a package says about where config and data live", &why, "this gate on a host with podman that answers"),
    };
    let root = staged_packages();
    let dist = root.join("dist");
    let deb = package(&dist, ".deb");
    let rpm = package(&dist, ".rpm");
    let runs = [
        (DEBIAN_IMAGE, format!("dpkg -i /pkg/{deb}"), "dpkg -r resolute".to_string()),
        (RPM_IMAGE, format!("rpm --define '_pkgverify_level digest' -i /pkg/{rpm}"), "rpm -e resolute".to_string()),
    ];
    let mut wrong = Vec::new();
    for (image, install, remove) in &runs {
        let Some(plain) = said_by_install_and_removal(&runtime, image, &dist, install, remove, None) else { let _ = std::fs::remove_dir_all(&root); return };
        let Some(moved) = said_by_install_and_removal(&runtime, image, &dist, install, remove, Some(DATA_ROOT)) else { let _ = std::fs::remove_dir_all(&root); return };
        if !plain.contains("~/.resolute") {
            wrong.push(format!("control, {image}: with no data_root the package does not name ~/.resolute:\n{plain}"));
        }
        let (installing, removing) = moved.split_once("REMOVING").unwrap_or((&moved, ""));
        for (when, said) in [("installing", installing), ("removing", removing)] {
            if !said.contains(DATA_ROOT) || said.contains("~/.resolute") {
                wrong.push(format!("{image}, {when}: data_root is {DATA_ROOT} and the package says:\n{said}"));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&root);
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}
