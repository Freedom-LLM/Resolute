#[path = "common/release_host.rs"]
mod release_host;

use std::path::Path;
use std::process::Command;

fn check(installed: &str, offered: &str, asked: &str) -> (bool, String) {
    let dir = resolute::storage::scratch::root().join(format!(
        "installer-step-back-{}-{}-{}",
        std::process::id(),
        installed.replace('.', "_"),
        offered.replace('.', "_")
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let stub = dir.join("resolute");
    std::fs::write(&stub, format!("#!/bin/sh\necho 'resolute {installed}'\n")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let installer = Path::new(env!("CARGO_MANIFEST_DIR")).join("install").join("install.sh");
    let driver = format!(
        "RESOLUTE_INSTALL_SOURCED=1 . '{}'; VERSION='{asked}'; INSTALL_DIR='{}'; refuse_a_step_back '{offered}' && echo proceeds",
        installer.display(),
        dir.display()
    );
    let out = Command::new("sh").arg("-c").arg(&driver).env("RESOLUTE_BASE_URL", "https://release.example.com").output().expect("sh runs the installer's check");
    let _ = std::fs::remove_dir_all(&dir);
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (said.contains("proceeds"), said)
}

#[test]
fn latest_naming_an_older_release_than_the_one_installed_replaces_nothing() {
    for (installed, offered) in [("0.9.0", "v0.8.2"), ("0.8.2", "v0.8.2-RC1"), ("0.10.0", "v0.9.9"), ("1.0.0", "v0.99.99"), ("0.8.2-RC10", "v0.8.2-RC9")] {
        let (proceeds, said) = check(installed, offered, "latest");
        assert!(
            !proceeds && said.contains("older than") && said.contains(&format!("install.sh | RESOLUTE_VERSION={offered} sh")),
            "with {installed} installed, a latest.txt naming {offered} was accepted, so a genuine older release replaces a newer one: {said}"
        );
    }
}

#[test]
fn control_a_newer_or_the_same_release_and_an_asked_for_older_one_still_install() {
    for (installed, offered, asked) in [
        ("0.8.2", "v0.9.0", "latest"),
        ("0.8.2-RC1", "v0.8.2", "latest"),
        ("0.8.2", "v0.8.2", "latest"),
        ("0.9.9", "v0.10.0", "latest"),
        ("0.8.2-RC9", "v0.8.2-RC10", "latest"),
        ("0.8.2-RC2", "v0.8.2-RC10", "latest"),
        ("0.9.0", "v0.8.2", "v0.8.2"),
    ] {
        let (proceeds, said) = check(installed, offered, asked);
        assert!(proceeds, "with {installed} installed and {asked} asked for, {offered} was refused: {said}");
    }
}

fn through_the_release_location(released_as: &str, installed: Option<&str>, latest: &str, asked: &str) -> (bool, String) {
    let work = resolute::storage::scratch::root().join(format!(
        "installer-step-back-hosted-{}-{}-{}-{}",
        std::process::id(),
        released_as.replace('.', "_"),
        latest.replace('.', "_"),
        installed.unwrap_or("none").replace('.', "_")
    ));
    let _ = std::fs::remove_dir_all(&work);
    let release = work.join(format!("v{latest}"));
    std::fs::create_dir_all(&release).unwrap();
    std::fs::write(release.join("latest.txt"), format!("{latest}\n")).unwrap();
    let bin = work.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    if let Some(installed) = installed {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(bin.join("resolute"), format!("#!/bin/sh\necho 'resolute {installed}'\n")).unwrap();
        std::fs::set_permissions(bin.join("resolute"), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let template = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("install/install.sh")).unwrap();
    let rendered = template.replace("RELEASED_AS=\"__FL_RELEASE_VERSION__\"", &format!("RELEASED_AS=\"{released_as}\""));
    assert_ne!(rendered, template, "the control failed: the installer no longer carries the release-version placeholder this row fills in");
    std::fs::write(work.join("install.sh"), rendered).unwrap();

    let host = release_host::ReleaseHost::serve(&work.join("github"));
    host.attach(&release);
    host.latest_is(latest);
    let driver = format!(
        "RESOLUTE_INSTALL_SOURCED=1 . '{}'; VERSION='{asked}'; INSTALL_DIR='{}'; version=\"$(resolve_version)\" || exit 1; refuse_a_step_back \"$version\" && echo \"proceeds $version\"",
        work.join("install.sh").display(),
        bin.display()
    );
    let mut command = Command::new("sh");
    command.arg("-c").arg(&driver).env("RESOLUTE_BASE_URL", host.base_url());
    host.trusted_by(&mut command);
    let out = command.output().expect("sh runs the installer's resolution");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let read_latest = host.asked_for("/releases/latest/download/latest.txt");
    drop(host);
    let _ = std::fs::remove_dir_all(&work);
    assert!(
        read_latest || asked != "latest",
        "the installer resolved latest without asking the release location for /releases/latest/download/latest.txt: {said}"
    );
    (said.contains("proceeds"), said)
}

#[test]
fn a_release_location_serving_an_older_latest_than_the_installers_own_release_installs_nothing() {
    let (proceeds, said) = through_the_release_location("0.9.0", None, "0.8.2", "latest");
    assert!(!proceeds, "a release location serving latest 0.8.2 was followed by an installer released as 0.9.0: {said}");
    assert!(
        said.contains("/releases/latest/download/latest.txt names v0.8.2, which is older than 0.9.0, the release this installer came with, so nothing was installed")
            && said.contains("/releases/latest/download/install.sh | RESOLUTE_VERSION=v0.8.2 sh"),
        "the floor refusal does not name the address it read, the two versions, and the way to install the older one on purpose: {said}"
    );
}

#[test]
fn a_release_location_serving_an_older_latest_than_the_installed_copy_replaces_nothing() {
    let (proceeds, said) = through_the_release_location("0.8.2", Some("0.9.0"), "0.8.2", "latest");
    assert!(!proceeds, "latest 0.8.2 replaced an installed 0.9.0: {said}");
    assert!(
        said.contains("/releases/latest/download/latest.txt names v0.8.2, which is older than the 0.9.0 installed at") && said.contains("/releases/latest/download/install.sh | RESOLUTE_VERSION=v0.8.2 sh"),
        "the refusal does not name the address it read and the copy it would have replaced: {said}"
    );
}

#[test]
fn control_through_the_release_location_a_newer_latest_and_an_asked_for_older_release_proceed() {
    let (proceeds, said) = through_the_release_location("0.8.2", Some("0.8.2"), "0.9.0", "latest");
    assert!(proceeds && said.contains("proceeds v0.9.0"), "a newer latest read through GitHub's redirects was refused: {said}");
    let (proceeds, said) = through_the_release_location("0.9.0", Some("0.9.0"), "0.9.0", "v0.8.2");
    assert!(proceeds && said.contains("proceeds v0.8.2"), "an older release asked for by name was refused: {said}");
}
