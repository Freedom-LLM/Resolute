mod common;
#[path = "common/enforcement.rs"]
mod enforcement;

use common::Fixture;
use resolute::update::apply::{Applied, Service, install_release, runs_from};
use resolute::update::release::{Fetched, Source, artifact_for, download_url, fetch_release, verify_release};
use resolute::security::signing::PublicKey;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");
const BASE: &str = "https://releases.example";
const TARGET: &str = "x86_64-unknown-linux-musl";

struct Folder(PathBuf);

impl Source for Folder {
    fn read_text(&mut self, url: &str) -> Result<String, String> {
        String::from_utf8(self.read_bytes(url)?).map_err(|_| format!("{url} is not text"))
    }

    fn read_bytes(&mut self, url: &str) -> Result<Vec<u8>, String> {
        let path = url.strip_prefix(BASE).ok_or_else(|| format!("{url} is not under the release location"))?;
        std::fs::read(self.0.join(path.trim_start_matches('/'))).map_err(|why| format!("{url}: {why}"))
    }
}

struct Keys {
    public: String,
    secret: PathBuf,
}

#[derive(Debug, PartialEq)]
enum Unstarted {
    Absent,
    Unusable(String),
}

fn started(command: &mut Command) -> Result<std::process::Output, Unstarted> {
    command.output().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            return Unstarted::Absent;
        }
        let program = command.get_program().to_os_string();
        let search = command.get_envs().find(|(name, _)| *name == "PATH").and_then(|(_, value)| value.map(|value| value.to_os_string()))
            .or_else(|| std::env::var_os("PATH")).unwrap_or_default();
        let found = std::env::split_paths(&search).map(|dir| dir.join(&program)).find(|candidate| candidate.exists())
            .unwrap_or_else(|| PathBuf::from(&program));
        Unstarted::Unusable(format!(
            "{} could not be started: {error}. Make it executable with `chmod +x {}` or remove it from PATH, then run this target again.",
            found.display(),
            found.display()
        ))
    })
}

fn keys(fixture: &Fixture, tag: &str) -> Result<Keys, Unstarted> {
    let secret = fixture.root.join(format!("{tag}.key"));
    let public = fixture.root.join(format!("{tag}.pub"));
    let made = started(Command::new("minisign").args(["-G", "-W", "-f", "-s"]).arg(&secret).arg("-p").arg(&public))?;
    assert!(made.status.success(), "minisign did not make a key: {}", String::from_utf8_lossy(&made.stderr));
    let text = std::fs::read_to_string(&public).unwrap();
    Ok(Keys { public: text.lines().nth(1).unwrap().trim().to_string(), secret })
}

fn ahead() -> String {
    format!("{}.0.0", resolute::update::Version::current().major + 1)
}

fn publish(folder: &Path, version: &str, binary: &[u8], keys: &Keys, checksum: Option<&str>) {
    publish_signed_as(folder, version, binary, keys, checksum, &artifact_for(version, TARGET).unwrap());
}

fn publish_signed_as(folder: &Path, version: &str, binary: &[u8], keys: &Keys, checksum: Option<&str>, signed_as: &str) {
    let artifact = artifact_for(version, TARGET).unwrap();
    let url = download_url(BASE, version, &artifact);
    let path = folder.join(url.strip_prefix(BASE).unwrap().trim_start_matches('/'));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, binary).unwrap();
    let signed = Command::new("minisign").args(["-S", "-s"]).arg(&keys.secret).arg("-m").arg(&path).arg("-t").arg(resolute::update::release::signed_comment(signed_as)).output().unwrap();
    assert!(signed.status.success(), "minisign did not sign: {}", String::from_utf8_lossy(&signed.stderr));
    let digest = Command::new("sha256sum").arg(&path).output().unwrap();
    let said = String::from_utf8_lossy(&digest.stdout).split_whitespace().next().unwrap().to_string();
    std::fs::write(format!("{}.sha256", path.display()), format!("{}  {artifact}\n", checksum.unwrap_or(&said))).unwrap();
}

fn with_minisign(fixture: &Fixture, tag: &str) -> Option<Keys> {
    match keys(fixture, tag) {
        Ok(found) => Some(found),
        Err(Unstarted::Absent) => {
            enforcement::stood_down(
                "a release signed and checked end to end",
                Some("minisign is not installed on this host, so no release can be signed here"),
                "install minisign and run this target again",
            );
            None
        }
        Err(Unstarted::Unusable(why)) => panic!("{why}"),
    }
}

#[test]
fn a_minisign_that_cannot_be_started_is_named_and_only_an_absent_one_is_not_installed() {
    let fixture = Fixture::new("update-minisign-start");
    let empty = fixture.root.join("empty-path");
    let unexecutable = fixture.root.join("unexecutable-path");
    std::fs::create_dir_all(&empty).unwrap();
    std::fs::create_dir_all(&unexecutable).unwrap();
    let planted = unexecutable.join("minisign");
    std::fs::write(&planted, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&planted, std::fs::Permissions::from_mode(0o644)).unwrap();
    let absent = started(Command::new("minisign").arg("-v").env("PATH", &empty));
    assert_eq!(absent.err(), Some(Unstarted::Absent), "the control failed: a minisign absent from PATH is not read as not installed");
    let unusable = started(Command::new("minisign").arg("-v").env("PATH", &unexecutable));
    match unusable {
        Err(Unstarted::Unusable(why)) => assert!(
            why.contains(&planted.display().to_string()) && why.contains("chmod +x"),
            "a minisign that could not be started does not name its path and the repair: {why}"
        ),
        other => panic!("a minisign on PATH without the execute bit was not reported as itself: {:?}", other.err()),
    }
}

#[test]
fn a_release_signed_by_the_trusted_key_is_fetched_and_verified() {
    let fixture = Fixture::new("update-verify");
    let Some(trusted) = with_minisign(&fixture, "trusted") else { return };
    let folder = fixture.root.join("releases");
    publish(&folder, &ahead(), b"the release", &trusted, None);
    let fetched = fetch_release(&mut Folder(folder), BASE, &ahead(), TARGET).unwrap();
    assert_eq!(fetched.binary, b"the release");
    verify_release(&fetched, &PublicKey::Embedded(trusted.public)).unwrap();
}

#[test]
fn a_release_signed_by_another_key_is_refused() {
    let fixture = Fixture::new("update-other-key");
    let Some(trusted) = with_minisign(&fixture, "trusted") else { return };
    let Some(other) = with_minisign(&fixture, "other") else { return };
    let folder = fixture.root.join("releases");
    publish(&folder, &ahead(), b"the release", &other, None);
    let fetched = fetch_release(&mut Folder(folder), BASE, &ahead(), TARGET).unwrap();
    let refused = verify_release(&fetched, &PublicKey::Embedded(trusted.public)).unwrap_err();
    assert!(refused.contains("not signed by the key this build trusts"), "{refused}");
}

#[test]
fn a_real_release_published_under_another_versions_name_is_refused() {
    let fixture = Fixture::new("update-renamed");
    let Some(trusted) = with_minisign(&fixture, "trusted") else { return };
    let folder = fixture.root.join("releases");
    publish_signed_as(&folder, &ahead(), b"an old release", &trusted, None, &artifact_for(&resolute::update::Version::current().to_string(), TARGET).unwrap());
    let fetched = fetch_release(&mut Folder(folder), BASE, &ahead(), TARGET).unwrap();
    let refused = verify_release(&fetched, &PublicKey::Embedded(trusted.public)).unwrap_err();
    assert!(refused.contains("published under another version's name"), "{refused}");
}

#[test]
fn a_download_that_does_not_match_its_checksum_is_refused() {
    let fixture = Fixture::new("update-checksum");
    let Some(trusted) = with_minisign(&fixture, "trusted") else { return };
    let folder = fixture.root.join("releases");
    publish(&folder, &ahead(), b"the release", &trusted, Some(&"0".repeat(64)));
    let refused = fetch_release(&mut Folder(folder), BASE, &ahead(), TARGET).unwrap_err();
    assert!(refused.contains("does not match the checksum"), "{refused}");
}

#[test]
fn a_build_with_no_key_installs_nothing() {
    let fetched = Fetched { version: ahead(), artifact: artifact_for(&ahead(), TARGET).unwrap(), binary: b"anything".to_vec(), signature: String::new() };
    let refused = verify_release(&fetched, &PublicKey::Absent).unwrap_err();
    assert!(refused.contains("no embedded signing key"), "{refused}");
}

#[test]
fn this_build_has_no_release_location_and_says_so() {
    let fixture = Fixture::new("update-cli");
    let check = fixture.cli(&["update", "check"]);
    assert!(check.ok && check.stdout.contains("checks nowhere for updates"), "{}", check.all());
    let update = fixture.cli(&["update", "--yes"]);
    assert_eq!(update.code(), 1, "{}", update.all());
    assert!(update.stderr.contains("checks nowhere for updates"), "{}", update.all());
    let recorded = resolute::daemon::updates::known_releases(&fixture.home());
    assert!(
        !recorded.installed && recorded.outcome.as_deref().is_some_and(|said| said.contains("checks nowhere for updates")) && recorded.outcome_at > 0,
        "a refused update left no outcome for the page to say: {recorded:?}"
    );
    let flag = fixture.cli(&["update", "--now"]);
    assert!(!flag.ok && flag.stderr.contains("does not take `--now`"), "{}", flag.all());
    let word = fixture.cli(&["update", "later"]);
    assert!(!word.ok && word.stderr.contains("usage: resolute update"), "{}", word.all());
}

fn installed(fixture: &Fixture) -> (PathBuf, resolute::update::service::Installed) {
    let folder = fixture.root.join("bin");
    std::fs::create_dir_all(&folder).unwrap();
    let exe = folder.join("resolute");
    std::fs::copy(BIN, &exe).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let service = resolute::update::service::Installed {
        layout: resolute::storage::Layout::at(fixture.home()),
        home: fixture.home(),
        exe: exe.clone(),
        stop_within: Duration::from_secs(30),
    };
    (exe, service)
}

fn a_rebuild_of_this_release() -> Fetched {
    let mut binary = std::fs::read(BIN).unwrap();
    binary.push(0);
    Fetched { version: resolute::cli::version_cmd::version().into(), artifact: String::new(), binary, signature: "signature".into() }
}

fn running_daemon(service: &mut resolute::update::service::Installed, exe: &Path) -> u32 {
    service.restart().unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(pid) = service.answering_pid() && runs_from(pid, exe) {
            return pid;
        }
        assert!(std::time::Instant::now() < deadline, "the installed daemon did not answer within 30 s");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn a_release_that_comes_alive_replaces_the_running_daemon() {
    let fixture = Fixture::new("update-alive");
    fixture.write_config("");
    let (exe, mut service) = installed(&fixture);
    let before = running_daemon(&mut service, &exe);
    let release = a_rebuild_of_this_release();
    let applied = install_release(&exe, &release, &mut service, Duration::from_secs(30)).unwrap();
    assert_eq!(applied, Applied::Installed { version: release.version.clone(), restarted: true });
    let after = service.answering_pid().expect("the daemon is not answering after the update");
    assert_ne!(before, after, "the daemon that answers is the one from before the update");
    assert!(runs_from(after, &exe), "the daemon that answers does not run the installed binary");
    assert!(resolute::update::apply::previous_of(&exe).exists());
}

#[test]
fn a_release_whose_daemon_does_not_start_is_rolled_back_and_the_old_daemon_runs() {
    let fixture = Fixture::new("update-dead");
    fixture.write_config("");
    let (exe, mut service) = installed(&fixture);
    let original = std::fs::read(&exe).unwrap();
    running_daemon(&mut service, &exe);
    let version = resolute::cli::version_cmd::version();
    let broken = format!("#!/bin/sh\ncase \"$1\" in version) echo \"resolute {version}\" ;; *) exit 1 ;; esac\n");
    let release = Fetched { version: version.into(), artifact: String::new(), binary: broken.into_bytes(), signature: "signature".into() };
    let applied = install_release(&exe, &release, &mut service, Duration::from_secs(5)).unwrap();
    assert!(matches!(&applied, Applied::RolledBack { why, .. } if why.contains("not running the new binary")), "{applied:?}");
    assert!(std::fs::read(&exe).unwrap() == original, "the previous binary was not put back");
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(pid) = service.answering_pid() && runs_from(pid, &exe) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "the previous daemon did not come back within 30 s");
        std::thread::sleep(Duration::from_millis(100));
    }
}

struct RestartThatLeavesTheOldDaemon(resolute::update::service::Installed);

impl Service for RestartThatLeavesTheOldDaemon {
    fn daemon_running(&mut self) -> bool {
        self.0.daemon_running()
    }
    fn restart(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn answering_pid(&mut self) -> Option<u32> {
        self.0.answering_pid()
    }
    fn answering_pid_within(&mut self, within: Duration) -> Result<Option<u32>, String> {
        self.0.answering_pid_within(within)
    }
}

#[test]
fn an_old_daemon_still_answering_is_not_taken_for_the_new_one() {
    let fixture = Fixture::new("update-old-answers");
    fixture.write_config("");
    let (exe, mut service) = installed(&fixture);
    let before = running_daemon(&mut service, &exe);
    let release = a_rebuild_of_this_release();
    let applied = install_release(&exe, &release, &mut RestartThatLeavesTheOldDaemon(service), Duration::from_secs(3)).unwrap();
    assert!(matches!(&applied, Applied::RolledBack { why, .. } if why.contains("not running the new binary")), "{applied:?}");
    assert!(runs_from(before, &exe), "the binary the old daemon runs was not put back");
}
