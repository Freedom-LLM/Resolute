mod common;

#[path = "common/release_host.rs"]
mod release_host;

#[path = "common/enforcement.rs"]
mod enforcement;

use resolute::security::signing::PublicKey;
use resolute::update::release::{self, Https};
use std::process::Command;
use std::time::{Duration, Instant};

fn ahead() -> String {
    format!("{}.0.0", resolute::update::Version::current().major + 1)
}

#[test]
fn github_release_redirects_are_bounded_https_and_verified() {
    measure(false);
}

#[test]
#[ignore = "builds a signed updater for the live stand-in; run this row separately"]
fn the_update_command_refuses_an_older_latest_and_an_http_redirect() {
    measure(true);
}

fn wire_mode(root: &std::path::Path, mode: &str) {
    let host = root.join("host");
    for name in ["unpublished", "redirect-off-https", "redirect-hops", "latest-without-latest-txt"] {
        match std::fs::remove_file(host.join(name)) {
            Ok(()) => {},
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => {},
            Err(why) => panic!("cannot reset {name}: {why}"),
        }
    }
    let flag = match mode {
        "normal" => return,
        "unpublished" => "unpublished",
        "http" => "redirect-off-https",
        "five" | "six" => "redirect-hops",
        "missing-latest" => "latest-without-latest-txt",
        _ => panic!("unknown release mode {mode}"),
    };
    std::fs::write(host.join(flag), mode).unwrap();
}

fn github_stand_in_source() -> Box<dyn release::Source + Send> {
    Box::new(Https)
}

fn measure(build_cli: bool) {
    for tool in ["openssl", "minisign", "python3", "sha256sum"] {
        if let Err(why) = Command::new(tool).arg("--version").output() {
            let why = format!("{tool} could not run on this host: {why}");
            enforcement::stood_down(
                "GitHub release redirects over verified TLS",
                Some(&why),
                "install openssl, minisign, python3 and sha256sum, then run cargo test --test github_release_redirects_gate -- --nocapture",
            );
            return;
        }
    }
    let fixture = common::Fixture::new("github-updater");
    let root = &fixture.root;
    let origins = release_host::ReleaseHost::serve(&root.join("host"));
    let cert = origins.cert();
    let public = root.join("sign.pub");
    let secret = root.join("sign.key");
    let made = Command::new("minisign")
        .args(["-G", "-W", "-f", "-s"])
        .arg(&secret)
        .arg("-p")
        .arg(&public)
        .output()
        .unwrap();
    assert!(made.status.success());
    let artifact = release::artifact_for(&ahead(), "x86_64-unknown-linux-musl").unwrap();
    let binary = root.join(&artifact);
    std::fs::write(&binary, b"a signed release through another origin").unwrap();
    let signed = Command::new("minisign")
        .args(["-S", "-s"])
        .arg(&secret)
        .arg("-m")
        .arg(&binary)
        .arg("-t")
        .arg(release::signed_comment(&artifact))
        .output()
        .unwrap();
    assert!(signed.status.success());
    let digest = Command::new("sha256sum").arg(&binary).output().unwrap();
    std::fs::write(root.join(format!("{artifact}.sha256")), &digest.stdout).unwrap();
    let runnable = release::artifact_for(&ahead(), release::this_target()).unwrap();
    assert_ne!(runnable, artifact, "the control failed: this build's own target is the stand-in artifact's, so no wrong-version release can be placed beside it");
    let wrong_version = root.join(&runnable);
    std::fs::write(&wrong_version, b"#!/bin/sh\ncp \"$RESOLUTE_HOME/update.json\" \"$RESOLUTE_HOME/../update-while-installing.json\"\necho resolute 0.0.0\n").unwrap();
    let signed = Command::new("minisign").args(["-S", "-s"]).arg(&secret).arg("-m").arg(&wrong_version).arg("-t").arg(release::signed_comment(&runnable)).output().unwrap();
    assert!(signed.status.success());
    let digest = Command::new("sha256sum").arg(&wrong_version).output().unwrap();
    std::fs::write(root.join(format!("{runnable}.sha256")), &digest.stdout).unwrap();
    let version = root.join(format!("v{}", ahead()));
    std::fs::create_dir(&version).unwrap();
    for path in [&binary, &root.join(format!("{artifact}.minisig")), &root.join(format!("{artifact}.sha256")), &wrong_version, &root.join(format!("{runnable}.minisig")), &root.join(format!("{runnable}.sha256"))] {
        std::fs::copy(path, version.join(path.file_name().unwrap())).unwrap();
    }
    std::fs::write(version.join("latest.txt"), ahead()).unwrap();
    origins.attach(&version);
    origins.latest_is(&ahead());
    let base = origins.base_url();
    let cli = root.join("signed-updater");
    if build_cli {
        let key = std::fs::read_to_string(&public)
            .unwrap()
            .lines()
            .nth(1)
            .unwrap()
            .to_string();
        let target = std::env::var_os("CARGO_TARGET_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_BIN_EXE_resolute"))
                    .parent()
                    .unwrap()
                    .parent()
                    .unwrap()
                    .to_path_buf()
            })
            .join("github-wire");
        let built = Command::new("cargo")
            .args(["build", "--bin", "resolute"])
            .env("CARGO_TARGET_DIR", &target)
            .env("CARGO_BUILD_JOBS", "8")
            .env("RESOLUTE_RELEASE_BASE_URL", &base)
            .env("RESOLUTE_MINISIGN_PUBKEY", key)
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        std::fs::copy(target.join("debug/resolute"), &cli).unwrap();
    }
    let mut command = Command::new(std::env::current_exe().unwrap());
    if build_cli {
        command.env("RESOLUTE_WIRE_CLI", &cli);
    }
    let child = command
        .args([
            "--exact",
            "github_release_redirects_child",
            "--ignored",
            "--nocapture",
        ])
        .env("SSL_CERT_FILE", &cert)
        .env("RESOLUTE_WIRE_BASE", &base)
        .env("RESOLUTE_WIRE_ROOT", root)
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    eprint!("{}", String::from_utf8_lossy(&child.stderr));
}

#[test]
#[ignore = "runs in a child with the stand-in certificate"]
fn github_release_redirects_child() {
    let Ok(base) = std::env::var("RESOLUTE_WIRE_BASE") else {
        eprintln!(
            "This helper is measured by github_release_redirects_are_bounded_https_and_verified in its certificate-bearing child process."
        );
        return;
    };
    let root = std::path::PathBuf::from(std::env::var_os("RESOLUTE_WIRE_ROOT").unwrap());
    if let Some(cli) = std::env::var_os("RESOLUTE_WIRE_CLI") {
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::write(root.join("home/config.toml"), "[update]\nmode = \"prompted\"\n").unwrap();
        let doctor = Command::new(&cli).args(["doctor", "--json"]).env("RESOLUTE_HOME", root.join("home")).output().unwrap();
        let rows: serde_json::Value = serde_json::from_slice(&doctor.stdout).unwrap();
        let row = rows["checks"].as_array().unwrap().iter().find(|row| row["check"] == "Release check").unwrap();
        assert_eq!(row["status"], "GREEN", "{row}");
        assert!(row["current"].as_str().unwrap().contains("no check recorded"), "{row}");
        assert!(!row["current"].as_str().unwrap().contains("0 consecutive"), "{row}");
        let result = Command::new(&cli)
            .args(["update", "--yes"])
            .env("RESOLUTE_HOME", root.join("home"))
            .env("SSL_CERT_FILE", root.join("missing-tls-root.pem"))
            .output()
            .unwrap();
        assert!(!result.status.success());
        let said = String::from_utf8_lossy(&result.stderr);
        assert!(
            said.contains("missing-tls-root.pem")
                && said.contains("operator must fix or unset SSL_CERT_FILE"),
            "{said}"
        );
        assert!(!resolute::update::apply::previous_of(std::path::Path::new(&cli)).exists());
        eprintln!("measured unreadable TLS root refusal and operator repair");
        wire_mode(&root, "unpublished");
        let checked = Command::new(&cli)
            .args(["update", "check"])
            .env("RESOLUTE_HOME", root.join("home"))
            .output().unwrap();
        assert!(!checked.status.success());
        let saved = resolute::daemon::updates::known_releases(&root.join("home"));
        assert!(saved.check_failed.is_some(), "the manual check failed but left no shared failure: {saved:?}");
        let stored: serde_json::Value = serde_json::from_slice(&std::fs::read(resolute::daemon::updates::known_file(&root.join("home"))).unwrap()).unwrap();
        assert_eq!(stored["check_failures"], 1);
        let checked_at = stored["checked_at"].as_i64().unwrap();
        assert!(checked_at > 0);
        assert_eq!(stored["next_check_at"], checked_at + 3600);
        std::fs::write(root.join("home/config.toml"), "[update]\nmode = \"prompted\"\n").unwrap();
        let config = resolute::config::load_for_the_daemon(&root.join("home")).unwrap();
        let layout = resolute::storage::Layout::at(root.join("home"));
        let log = resolute::daemon::log::DaemonLog::open(&root.join("automatic-check.log"), false).unwrap();
        let checking = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let requests = std::fs::read_to_string(root.join("host/requests.log")).unwrap();
        let asking = resolute::daemon::updates::Asking { location: Some(base.clone()), source: github_stand_in_source };
        resolute::daemon::updates::check_and_act(&root.join("home"), &layout, Some(&config), checked_at + 3599, &checking, &asking, &|_| {}, &log);
        assert!(!checking.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(std::fs::read_to_string(root.join("host/requests.log")).unwrap(), requests, "the daemon bypassed a manual check's one-hour retry");
        resolute::daemon::updates::check_and_act(&root.join("home"), &layout, Some(&config), checked_at + 3600, &checking, &asking, &|_| {}, &log);
        let until = Instant::now() + Duration::from_secs(5);
        while checking.load(std::sync::atomic::Ordering::SeqCst) && Instant::now() < until { std::thread::yield_now(); }
        assert!(!checking.load(std::sync::atomic::Ordering::SeqCst));
        let stored: serde_json::Value = serde_json::from_slice(&std::fs::read(resolute::daemon::updates::known_file(&root.join("home"))).unwrap()).unwrap();
        assert_eq!(stored["check_failures"], 2, "automatic and manual failures did not share one count");

        wire_mode(&root, "normal");
        let checked = Command::new(&cli)
            .args(["update", "check"])
            .env("RESOLUTE_HOME", root.join("home"))
            .output().unwrap();
        assert!(checked.status.success(), "{}", String::from_utf8_lossy(&checked.stderr));
        let stored: serde_json::Value = serde_json::from_slice(&std::fs::read(resolute::daemon::updates::known_file(&root.join("home"))).unwrap()).unwrap();
        assert_eq!(stored["check_failures"], 0);
        assert!(stored["check_failed"].is_null());
        assert_eq!(stored["next_check_at"].as_i64().unwrap(), stored["checked_at"].as_i64().unwrap() + resolute::daemon::updates::CHECK_EVERY_SECS);
        eprintln!("measured manual failure/success in the daemon and page's shared check record");

    }

    {
        assert_eq!(release::latest(&mut Https, &base).unwrap(), ahead());
        eprintln!("measured latest through two HTTPS redirects");
        wire_mode(&root, "missing-latest");
        let before = std::fs::read_to_string(root.join("host/requests.log")).unwrap();
        let refused = release::latest(&mut Https, &base).unwrap_err();
        assert!(refused.contains("The latest release has no latest.txt asset") && refused.contains("Resolute maintainer"), "{refused}");
        assert!(!refused.contains("not published for anonymous download") && !refused.contains("make the repository public"), "{refused}");
        let after = std::fs::read_to_string(root.join("host/requests.log")).unwrap();
        let measured = after.strip_prefix(&before).unwrap();
        assert!(measured.contains("github 302 /releases/latest/download/latest.txt") && measured.contains(&format!("github 404 /releases/download/v{}/latest.txt", ahead())), "{measured}");
        assert!(!measured.contains("objects "), "a missing tagged asset reached the asset origin: {measured}");
        if let Some(cli) = std::env::var_os("RESOLUTE_WIRE_CLI") {
            let original = std::fs::read(&cli).unwrap();
            let response = Command::new(&cli).args(["update", "--yes"]).env("RESOLUTE_HOME", root.join("home")).output().unwrap();
            assert!(!response.status.success());
            let said = String::from_utf8_lossy(&response.stderr);
            assert!(said.contains("The latest release has no latest.txt asset") && !said.contains("not published for anonymous download"), "{said}");
            assert_eq!(std::fs::read(&cli).unwrap(), original);
            assert!(!resolute::update::apply::previous_of(std::path::Path::new(&cli)).exists());
        }
        wire_mode(&root, "normal");
        eprintln!("measured latest 302 to a tagged missing latest.txt: no private-repository diagnosis and no installation");
    }
    {
        let fetched =
            release::fetch_release(&mut Https, &base, &ahead(), "x86_64-unknown-linux-musl")
                .unwrap();
        assert_eq!(fetched.binary, b"a signed release through another origin");
        let key = std::fs::read_to_string(root.join("sign.pub"))
            .unwrap()
            .lines()
            .nth(1)
            .unwrap()
            .to_string();
        release::verify_release(&fetched, &PublicKey::Embedded(key)).unwrap();
        eprintln!("measured artifact, checksum and signature through another HTTPS origin");
    }
    {
        wire_mode(&root, "unpublished");
        let refused = release::latest(&mut Https, &base).unwrap_err();
        assert!(
            refused.contains("404")
                && refused.contains("not published for anonymous download")
                && refused.contains("Resolute maintainer")
                && refused.contains("Nothing was installed"),
            "{refused}"
        );
        if let Some(cli) = std::env::var_os("RESOLUTE_WIRE_CLI") {
            let original = std::fs::read(&cli).unwrap();
            let result = Command::new(&cli)
                .args(["update", "--yes"])
                .env("RESOLUTE_HOME", root.join("home"))
                .output()
                .unwrap();
            assert!(!result.status.success());
            let said = String::from_utf8_lossy(&result.stderr);
            assert!(
                said.contains("not published for anonymous download")
                    && said.contains("Resolute maintainer"),
                "{said}"
            );
            assert_eq!(std::fs::read(&cli).unwrap(), original);
            assert!(!resolute::update::apply::previous_of(std::path::Path::new(&cli)).exists());
        }
        eprintln!("measured anonymous unpublished-release refusal: no installation");
    }
    {
        wire_mode(&root, "http");
        let refused = release::latest(&mut Https, &base).unwrap_err();
        if let Some(cli) = std::env::var_os("RESOLUTE_WIRE_CLI") {
            let original = std::fs::read(&cli).unwrap();
            let refused = Command::new(&cli)
                .args(["update", "--yes"])
                .env("RESOLUTE_HOME", root.join("home"))
                .output()
                .unwrap();
            assert!(!refused.status.success());
            let said = String::from_utf8_lossy(&refused.stderr);
            assert!(
                said.contains("http://127.0.0.1:")
                    && said.contains("Resolute maintainer")
                    && said.contains("Nothing was installed"),
                "{said}"
            );
            assert_eq!(std::fs::read(&cli).unwrap(), original);
            assert!(!resolute::update::apply::previous_of(std::path::Path::new(&cli)).exists());
        }
        assert!(
            refused.contains("http://127.0.0.1:")
                && refused.contains("Resolute maintainer")
                && refused.contains("Nothing was installed"),
            "{refused}"
        );
        wire_mode(&root, "five");
        assert_eq!(release::latest(&mut Https, &base).unwrap(), ahead());
        wire_mode(&root, "six");
        let refused = release::latest(&mut Https, &base).unwrap_err();
        assert!(
            refused.contains("five redirects")
                && refused.contains("/hop/6")
                && refused.contains("Resolute maintainer"),
            "{refused}"
        );
        let requests = std::fs::read_to_string(root.join("host/requests.log")).unwrap();
        assert!(
            !requests.lines().any(|line| line.split(' ').nth(2) == Some("/hop/6")) && !requests.lines().any(|line| line.starts_with("plain ")) && !requests.contains("/forbidden"),
            "{requests}"
        );
        wire_mode(&root, "normal");
        if let Some(cli) = std::env::var_os("RESOLUTE_WIRE_CLI") {
            let original = std::fs::read(&cli).unwrap();
            let result = Command::new(&cli).args(["update", "--yes"]).env("RESOLUTE_HOME", root.join("home")).output().unwrap();
            let said = String::from_utf8_lossy(&result.stderr);
            assert!(!result.status.success() && said.contains(&ahead()), "the release that answers with another version was not refused: {said}");
            assert_eq!(std::fs::read(&cli).unwrap(), original, "the refused release was left in place");
            let stored: serde_json::Value = serde_json::from_slice(&std::fs::read(resolute::daemon::updates::known_file(&root.join("home"))).unwrap()).unwrap();
            assert_eq!(stored["installed"], false, "{stored}");
            assert_eq!(stored["failed_version"], ahead().as_str(), "`resolute update --yes` refused the update to {release}, and the record it leaves does not name the version that failed, so reaching {release} another way cannot quiet the notice:\n{stored}\n{said}", release = ahead());
            eprintln!("measured resolute update --yes: a placed release that answers with another version is put back and the record names {}", ahead());
            let captured = root.join("update-while-installing.json");
            let while_installing: serde_json::Value = serde_json::from_slice(&std::fs::read(&captured).unwrap_or_else(|why| panic!("the control failed: the placed release did not copy the record the updater keeps while it installs ({why})"))).unwrap();
            assert!(while_installing["outcome"].as_str().is_some_and(|said| said.contains(&format!("Installing {}", ahead()))), "the control failed: the record copied mid-install is not the install in progress: {while_installing}");
            let judged = root.join("judged-while-installing");
            std::fs::create_dir_all(&judged).unwrap();
            std::fs::write(judged.join("config.toml"), "[update]\nmode = \"automatic\"\n").unwrap();
            let config = resolute::config::load_for_the_daemon(&judged).unwrap();
            let mut shown = Vec::new();
            for (age, told) in [(0, false), (86400, true)] {
                let mut record = while_installing.clone();
                record["outcome_at"] = serde_json::json!(record["outcome_at"].as_i64().unwrap() - age);
                std::fs::write(resolute::daemon::updates::known_file(&judged), record.to_string()).unwrap();
                let status = resolute::daemon::updates::update_status(&judged, Some(&config));
                if status["notice"].is_string() != told {
                    shown.push(format!("{age} s after the install began: notice {}", status["notice"]));
                }
            }
            assert!(shown.is_empty(), "an install still in progress is told as a failure, or one never confirmed is not told at all:\n{}\nrecord kept while installing: {while_installing}", shown.join("\n"));
            eprintln!("measured resolute update --yes: the record kept while it installs is not told as a failure until its window has passed");
        }
        let older = root.join("host/tree/v0.0.1");
        std::fs::create_dir_all(&older).unwrap();
        std::fs::write(older.join("latest.txt"), "0.0.1").unwrap();
        std::fs::write(root.join("host/latest"), "0.0.1").unwrap();
        assert!(matches!(
            resolute::update::check(
                &mut Https,
                Some(&base),
                resolute::cli::version_cmd::version()
            ),
            resolute::update::CheckResult::UpToDate { .. }
        ));
        if let Some(cli) = std::env::var_os("RESOLUTE_WIRE_CLI") {
            let original = std::fs::read(&cli).unwrap();
            let result = Command::new(&cli)
                .args(["update", "--yes"])
                .env("RESOLUTE_HOME", root.join("home"))
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            assert!(String::from_utf8_lossy(&result.stdout).contains("Resolute is up to date"));
            assert_eq!(std::fs::read(&cli).unwrap(), original);
            assert!(!resolute::update::apply::previous_of(std::path::Path::new(&cli)).exists());
            eprintln!(
                "measured resolute update: older latest refused and HTTP redirect installs nothing"
            );
        }
        let requests = std::fs::read_to_string(root.join("host/requests.log")).unwrap();
        assert!(
            !requests.contains("resolute-v0.0.1"),
            "an older artifact was requested: {requests}"
        );
        assert!(!root.join("resolute.previous").exists());
        eprintln!("measured HTTP refusal, sixth-hop refusal and older latest");
    }
}

#[test]
fn the_shared_release_asset_origin_has_the_measured_opaque_shape() {
    for tool in ["openssl", "python3", "curl"] {
        if let Err(why) = Command::new(tool).arg("--version").output() {
            enforcement::stood_down("shared GitHub release asset shape", Some(&format!("{tool}: {why}")), "install openssl, python3 and curl, then rerun this gate");
            return;
        }
    }
    let fixture = common::Fixture::new("shared-release-asset-shape");
    let folder = fixture.root.join(format!("v{}", ahead()));
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("latest.txt"), ahead()).unwrap();
    let host = release_host::ReleaseHost::serve(&fixture.root.join("host"));
    host.attach(&folder);
    host.latest_is(&ahead());
    let response = Command::new("curl").args(["-sS", "--cacert"]).arg(host.cert()).args(["-D", "-", "-o", "/dev/null"]).arg(format!("{}/download/v{}/latest.txt", host.base_url(), ahead())).output().unwrap();
    assert!(response.status.success(), "{}", String::from_utf8_lossy(&response.stderr));
    let headers = String::from_utf8(response.stdout).unwrap();
    let location = headers.lines().find_map(|line| line.strip_prefix("Location: ")).unwrap();
    assert!(regex::Regex::new(r"^https://127\.0\.0\.1:[0-9]+/github-production-release-asset/[0-9]+/[0-9a-f-]{36}\?response-content-disposition=.*&response-content-type=application%2Foctet-stream&sig=").unwrap().is_match(location), "{headers}");
    let response = Command::new("curl").args(["-sS", "--cacert"]).arg(host.cert()).args(["-D", "-", "-o", "/dev/null"]).arg(location).output().unwrap();
    assert!(response.status.success());
    let headers = String::from_utf8(response.stdout).unwrap();
    assert!(headers.contains("200 OK") && headers.contains("Content-Type: application/octet-stream"), "{headers}");
    for wrong in [format!("{}/objects/v{}/latest.txt", host.objects_origin(), ahead()), location.replace("sig=stand-in", "sig=wrong")] {
        let response = Command::new("curl").args(["-sS", "--cacert"]).arg(host.cert()).args(["-D", "-", "-o", "/dev/null"]).arg(wrong).output().unwrap();
        assert!(String::from_utf8(response.stdout).unwrap().contains("404 Not Found"));
    }
}
