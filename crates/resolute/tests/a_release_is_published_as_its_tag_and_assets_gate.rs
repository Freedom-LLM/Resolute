#[path = "common/release_host.rs"]
mod release_host;

#[path = "common/enforcement.rs"]
mod enforcement;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use release_host::ReleaseHost;

static NEXT: AtomicUsize = AtomicUsize::new(0);

const TOKEN: &str = "github_pat_stand_in_0123456789";

fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn run(command: &mut Command) -> (bool, String) {
    let output = command.stdin(Stdio::null()).output().expect("the command starts");
    let body = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    println!("exit: {:?}\n{body}", output.status.code());
    (output.status.success(), body)
}

fn executable(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).expect("a file");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("a mode");
}

struct Release {
    root: PathBuf,
    version: String,
    host: ReleaseHost,
}

impl Release {
    fn signed() -> Option<Release> {
        Release::signed_for("x86_64")
    }

    fn signed_for(arch: &str) -> Option<Release> {
        for tool in ["minisign", "curl", "python3", "openssl", "sha256sum"] {
            let found = std::env::var_os("PATH")
                .map(|paths| std::env::split_paths(&paths).any(|dir| dir.join(tool).is_file()))
                .unwrap_or(false);
            if !found {
                enforcement::stood_down(
                    "publishing a signed release through the GitHub stand-in",
                    Some(&format!("{tool} is not on PATH, and this gate signs, serves and publishes a real release with it")),
                    "this gate on a host with minisign, curl, python3, openssl and sha256sum",
                );
                return None;
            }
        }
        let root = resolute::storage::scratch::root().join(format!(
            "release-publish-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["ops", "install", "dist"] {
            std::fs::create_dir_all(root.join(dir)).expect("a release directory");
        }
        for script in ["ops/sign-release.sh", "ops/publish-release.sh", "install/install.sh", "VERSION"] {
            std::fs::copy(crate_root().join(script), root.join(script)).expect("a release file");
        }
        let version = std::fs::read_to_string(root.join("VERSION")).expect("a version").trim().to_string();
        let (ok, out) = run(Command::new("minisign")
            .args(["-G", "-W", "-s"])
            .arg(root.join("test.key"))
            .arg("-p")
            .arg(root.join("test.pub")));
        assert!(ok, "could not generate a signing key: {out}");
        let key = std::fs::read_to_string(root.join("test.pub")).expect("the public key").lines().nth(1).expect("a key line").trim().to_string();
        let name = format!("resolute-v{version}-{arch}-linux-musl");
        executable(
            &root.join("dist").join(&name),
            &format!("#!/bin/sh\nKEY={key}\nLOCATION=https://github.com/Freedom-LLM/Resolute/releases\necho resolute\n"),
        );
        let (ok, out) = run(Command::new("sh").arg("-c").arg(format!("sha256sum '{name}' > '{name}.sha256'")).current_dir(root.join("dist")));
        assert!(ok, "the control failed: a checksum could not be written: {out}");
        let (ok, out) = run(Command::new("sh")
            .arg(root.join("ops/sign-release.sh"))
            .env_remove("RESOLUTE_RELEASE_BASE_URL")
            .env("RESOLUTE_SECRET_KEY", root.join("test.key")));
        assert!(ok, "the control failed: the release did not sign: {out}");
        let host = ReleaseHost::serve(&root.join("github"));
        host.latest_is("0.0.1");
        Some(Release { root, version, host })
    }

    fn tag(&self) -> String {
        format!("v{}", self.version)
    }

    fn folder(&self) -> PathBuf {
        self.root.join("dist/publish").join(self.tag())
    }

    fn assets(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.folder())
            .expect("the release folder")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn token_file(&self, mode: u32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let file = self.root.join("github-token");
        std::fs::write(&file, format!("{TOKEN}\n")).expect("a token file");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).expect("a mode");
        file
    }

    fn publish(&self, environment: &[(&str, &str)], args: &[&str]) -> (bool, String) {
        let mut command = Command::new("sh");
        command
            .arg(self.root.join("ops/publish-release.sh"))
            .args(args)
            .env_remove("RESOLUTE_GITHUB_TOKEN")
            .env_remove("RESOLUTE_GITHUB_TOKEN_FILE")
            .env_remove("RESOLUTE_RELEASE_BASE_URL")
            .env("RESOLUTE_GITHUB_API", self.host.api_url());
        for (name, value) in environment {
            command.env(name, value);
        }
        self.host.trusted_by(&mut command);
        run(&mut command)
    }

    fn publish_with_file(&self, args: &[&str]) -> (bool, String) {
        let file = self.token_file(0o600);
        self.publish(&[("RESOLUTE_GITHUB_TOKEN_FILE", file.to_str().unwrap())], args)
    }

    fn calls(&self) -> Vec<(String, String)> {
        self.host
            .api_requests()
            .iter()
            .map(|call| (call["method"].as_str().unwrap_or("").to_string(), call["path"].as_str().unwrap_or("").to_string()))
            .collect()
    }

    fn uploaded(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .host
            .api_requests()
            .iter()
            .filter(|call| call["status"] == 201 && call["path"].as_str().is_some_and(|path| path.starts_with("/uploads/")))
            .filter_map(|call| call["sent"].as_str().map(str::to_string))
            .collect();
        names.sort();
        names
    }
}

impl Drop for Release {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn control_the_release_is_created_for_its_tag_and_every_file_is_uploaded_as_an_asset() {
    let Some(release) = Release::signed() else { return };
    let tag = release.tag();
    release.host.tag_is_pushed(&tag);
    let (ok, out) = release.publish_with_file(&[]);
    assert!(ok, "the publish did not finish: {out}");

    let calls = release.calls();
    assert_eq!(
        calls[..4].to_vec(),
        vec![
            ("GET".to_string(), format!("/repos/Freedom-LLM/Resolute/git/ref/tags/{tag}")),
            ("GET".to_string(), format!("/repos/Freedom-LLM/Resolute/releases/tags/{tag}")),
            ("GET".to_string(), "/repos/Freedom-LLM/Resolute/releases?per_page=100".to_string()),
            ("POST".to_string(), "/repos/Freedom-LLM/Resolute/releases".to_string()),
        ],
        "the publish did not check the tag, look for the release and for a draft left behind, and create it, in that order: {calls:#?}"
    );
    let created = &release.host.api_requests()[3]["sent"];
    assert_eq!(created["tag_name"], tag.as_str(), "the release was created for another tag: {created}");
    assert_eq!(created["draft"], true, "the release was created published, so it is the latest one before any of its assets is there: {created}");
    let requests = release.host.api_requests();
    let last = requests.last().expect("calls were made");
    assert!(
        last["method"] == "PATCH" && last["path"].as_str().is_some_and(|path| path.starts_with("/repos/Freedom-LLM/Resolute/releases/")),
        "the last call is not the one that publishes the draft: {last}"
    );
    assert_eq!(last["sent"]["draft"], false, "the last call did not publish the draft: {last}");
    assert_eq!(last["sent"]["make_latest"], "true", "a release carrying latest.txt was not made the latest: {last}");
    let uploads: Vec<&str> = requests
        .iter()
        .filter(|call| call["path"].as_str().is_some_and(|path| path.starts_with("/uploads/")))
        .filter_map(|call| call["sent"].as_str())
        .collect();
    assert_eq!(uploads.last(), Some(&"latest.txt"), "latest.txt was not the last asset uploaded: {uploads:?}");

    assert_eq!(release.uploaded(), release.assets(), "the uploaded assets are not the files in the release folder");
    for name in release.assets() {
        assert_eq!(
            std::fs::read(release.root.join("github/tree").join(&tag).join(&name)).expect("the uploaded asset"),
            std::fs::read(release.folder().join(&name)).expect("the release file"),
            "{name} as uploaded is not the file in the release folder"
        );
    }
    for call in release.host.api_requests() {
        assert_eq!(call["authorization"], format!("Bearer {TOKEN}").as_str(), "a call went to GitHub without the token header: {call}");
        assert_eq!(call["accept"], "application/vnd.github+json", "a call did not ask for GitHub's JSON: {call}");
    }
    assert!(
        out.trim_end().ends_with(&format!("Published: https://github.com/Freedom-LLM/Resolute/releases/tag/{tag}")),
        "the publish does not end on the release's address: {out}"
    );
    assert!(!out.contains(TOKEN), "the publish printed the token: {out}");

    let landed = release.root.join("latest-fetched");
    let mut fetch = Command::new("curl");
    fetch
        .args(["-fsSL", "--proto", "=https", "--proto-redir", "=https", "--max-redirs", "5", "--tlsv1.2", "-o"])
        .arg(&landed)
        .arg(format!("{}/latest/download/latest.txt", release.host.base_url()));
    release.host.trusted_by(&mut fetch);
    let (ok, said) = run(&mut fetch);
    assert!(ok, "the published release's latest.txt cannot be fetched the way an installer fetches it: {said}");
    assert_eq!(std::fs::read_to_string(&landed).expect("latest.txt").trim(), release.version, "the latest release does not name the version just published");
}

#[test]
fn a_release_without_latest_txt_is_not_made_the_latest() {
    let Some(release) = Release::signed_for("aarch64") else { return };
    let tag = release.tag();
    assert!(!release.folder().join("latest.txt").exists(), "the control failed: the signer wrote latest.txt with no x86-64 artifact");
    release.host.tag_is_pushed(&tag);
    let (ok, out) = release.publish_with_file(&[]);
    assert!(ok, "{out}");
    let published = release.host.api_requests().into_iter().rfind(|call| call["method"] == "PATCH").expect("the draft was published");
    assert_eq!(published["sent"]["make_latest"], "false", "a release with no latest.txt was made the latest, so every installer resolving latest finds nothing: {published}");
    assert!(out.contains("not marked latest"), "{out}");
}

#[test]
fn without_a_token_nothing_is_sent() {
    let Some(release) = Release::signed() else { return };
    release.host.tag_is_pushed(&release.tag());
    let (ok, out) = release.publish(&[], &[]);
    assert!(!ok, "a publish with no token went ahead: {out}");
    assert!(out.contains("No GitHub token") && out.contains("RESOLUTE_GITHUB_TOKEN_FILE") && out.contains("contents:write"), "{out}");
    assert!(release.calls().is_empty(), "a request reached GitHub with no token: {:#?}", release.calls());
}

#[test]
fn a_token_file_other_users_can_read_is_refused() {
    let Some(release) = Release::signed() else { return };
    release.host.tag_is_pushed(&release.tag());
    let file = release.token_file(0o644);
    let (ok, out) = release.publish(&[("RESOLUTE_GITHUB_TOKEN_FILE", file.to_str().unwrap())], &[]);
    assert!(!ok && out.contains("can be read by other users") && out.contains("chmod 600"), "{out}");
    assert!(release.calls().is_empty(), "{:#?}", release.calls());
}

#[test]
fn a_token_given_as_an_argument_is_refused_and_not_repeated() {
    let Some(release) = Release::signed() else { return };
    release.host.tag_is_pushed(&release.tag());
    let (ok, out) = release.publish(&[], &[TOKEN]);
    assert!(!ok && out.contains("never from an argument"), "{out}");
    assert!(!out.contains(TOKEN), "the refusal repeated the argument, which may be a token: {out}");
    assert!(release.calls().is_empty(), "{:#?}", release.calls());
}

#[test]
fn a_release_folder_with_an_unsigned_artifact_is_refused_before_github_is_asked() {
    let Some(release) = Release::signed() else { return };
    release.host.tag_is_pushed(&release.tag());
    let artifact = format!("resolute-{}-x86_64-linux-musl", release.tag());
    std::fs::remove_file(release.folder().join(format!("{artifact}.minisig"))).expect("the signature");
    let (ok, out) = release.publish_with_file(&[]);
    assert!(!ok && out.contains(&format!("{artifact} has no .minisig beside it")) && out.contains("ops/sign-release.sh"), "{out}");
    assert!(release.calls().is_empty(), "an unsigned release reached GitHub: {:#?}", release.calls());
}

#[test]
fn a_tag_that_was_not_pushed_gets_no_release() {
    let Some(release) = Release::signed() else { return };
    let (ok, out) = release.publish_with_file(&[]);
    assert!(!ok && out.contains(&format!("git push origin {}", release.tag())), "{out}");
    assert!(
        !release.calls().iter().any(|(method, _)| method == "POST"),
        "a release was created for a tag GitHub would make itself from the default branch: {:#?}",
        release.calls()
    );
}

#[test]
fn a_release_that_exists_is_left_alone_unless_its_assets_are_to_be_replaced() {
    let Some(release) = Release::signed() else { return };
    let tag = release.tag();
    release.host.tag_is_pushed(&tag);
    let (ok, out) = release.publish_with_file(&[]);
    assert!(ok, "the control failed: the first publish did not finish: {out}");
    let first = release.host.api_requests().len();

    let (ok, out) = release.publish_with_file(&[]);
    assert!(!ok, "a second publish over an existing release went ahead: {out}");
    assert!(
        out.contains(&format!("already exists at https://github.com/Freedom-LLM/Resolute/releases/tag/{tag}")) && out.contains("--replace-assets"),
        "{out}"
    );
    assert!(
        !release.host.api_requests()[first..].iter().any(|call| call["method"] != "GET"),
        "the refused publish changed the release: {:#?}",
        &release.host.api_requests()[first..]
    );

    let before = release.host.api_requests().len();
    let (ok, out) = release.publish(&[("RESOLUTE_GITHUB_TOKEN", TOKEN)], &["--replace-assets"]);
    assert!(ok, "replacing the assets of the existing release did not finish: {out}");
    let after = &release.host.api_requests()[before..];
    let removed = after.iter().filter(|call| call["method"] == "DELETE" && call["status"] == 204).count();
    let uploaded: Vec<&str> = after
        .iter()
        .filter(|call| call["status"] == 201 && call["path"].as_str().is_some_and(|path| path.starts_with("/uploads/")))
        .filter_map(|call| call["sent"].as_str())
        .collect();
    let renamed = after.iter().filter(|call| call["method"] == "PATCH" && call["status"] == 200 && call["path"].as_str().is_some_and(|path| path.contains("/releases/assets/"))).count();
    assert_eq!(removed, release.assets().len(), "every old asset sharing a name with a file in the folder was not removed: {after:#?}");
    assert_eq!(uploaded.len(), release.assets().len(), "every file was not uploaded again: {after:#?}");
    assert!(
        uploaded.iter().all(|name| name.ends_with(".replacing")),
        "a replacement was uploaded under its final name, so the old asset had to be removed before the new one was there: {uploaded:?}"
    );
    assert_eq!(uploaded.last(), Some(&"latest.txt.replacing"), "latest.txt was not replaced last: {uploaded:?}");
    assert_eq!(renamed, release.assets().len(), "every replacement was not renamed to its final name: {after:#?}");
    assert!(!after.iter().any(|call| call["method"] == "POST" && call["path"] == "/repos/Freedom-LLM/Resolute/releases"), "a second release was created: {after:#?}");
    assert_eq!(release.host.release_assets(&tag), release.assets(), "the release does not hold exactly the folder's files after the replacement");
}

#[test]
fn a_github_address_that_is_not_https_is_never_sent_the_token() {
    let Some(release) = Release::signed() else { return };
    release.host.tag_is_pushed(&release.tag());
    let file = release.token_file(0o600);
    let plain = release.host.api_url().replace("https://", "http://");
    let (ok, out) = release.publish(&[("RESOLUTE_GITHUB_TOKEN_FILE", file.to_str().unwrap()), ("RESOLUTE_GITHUB_API", plain.as_str())], &[]);
    assert!(!ok && out.contains("RESOLUTE_GITHUB_API") && out.contains("not an https:// address"), "{out}");
    assert!(release.calls().is_empty(), "{:#?}", release.calls());

    release.host.uploads_over_http(true);
    let (ok, out) = release.publish_with_file(&[]);
    assert!(!ok && out.contains("which is not https://") && out.contains("Nothing was uploaded"), "{out}");
    assert!(release.uploaded().is_empty(), "an asset was uploaded to an address that is not https: {:#?}", release.calls());
}

#[test]
fn the_token_is_never_on_a_command_line() {
    let script = std::fs::read_to_string(crate_root().join("ops/publish-release.sh")).expect("the publish script");
    let joined = script.replace("\\\n", " ");
    let curl_lines: Vec<&str> = joined.lines().filter(|line| line.trim_start().starts_with("curl ")).collect();
    assert_eq!(curl_lines.len(), 1, "the publish script makes calls this row was not written against: {curl_lines:#?}");
    for line in curl_lines {
        assert!(!line.contains("TOKEN"), "the token is on curl's command line, where every user can read it: {line}");
        assert!(line.contains("-H @\"$WORK/authorization\""), "the token header is not read from a file: {line}");
        assert!(line.contains("--proto '=https'"), "a call to GitHub is not held to https: {line}");
    }
    assert!(
        script.contains("unset TOKEN RESOLUTE_GITHUB_TOKEN"),
        "the token stays in the environment of every program the script runs after it is written to the header file"
    );
}

#[test]
fn a_release_signed_with_no_location_set_installs_from_the_github_releases() {
    let Some(release) = Release::signed() else { return };
    let line = "BASE_URL=\"${RESOLUTE_BASE_URL:-https://github.com/Freedom-LLM/Resolute/releases}\"";
    for rendered in [release.root.join("dist/install.sh"), release.folder().join("install.sh")] {
        let script = std::fs::read_to_string(&rendered).unwrap_or_else(|err| panic!("{} is not there: {err}", rendered.display()));
        assert!(
            script.lines().any(|held| held == line),
            "sign-release.sh, run with RESOLUTE_RELEASE_BASE_URL unset, did not render `{line}` into {}: {:?}",
            rendered.display(),
            script.lines().find(|held| held.starts_with("BASE_URL="))
        );
    }
}

fn from_latest(host: &ReleaseHost, root: &Path, name: &str) -> Option<String> {
    let landed = root.join(format!("window-{name}"));
    let _ = std::fs::remove_file(&landed);
    let mut fetch = Command::new("curl");
    fetch
        .args(["-fsSL", "--proto", "=https", "--proto-redir", "=https", "--max-redirs", "5", "--tlsv1.2", "-o"])
        .arg(&landed)
        .arg(format!("{}/latest/download/{name}", host.base_url()));
    host.trusted_by(&mut fetch);
    let ok = fetch.stdin(Stdio::null()).output().expect("curl runs").status.success();
    ok.then(|| release_host::absent_or_read(&landed))
}

fn an_earlier_release_is_latest(release: &Release) -> String {
    let earlier = release.root.join("v0.0.1");
    std::fs::create_dir_all(&earlier).expect("an earlier release");
    std::fs::write(earlier.join("latest.txt"), "0.0.1\n").expect("an asset");
    std::fs::write(earlier.join("install.sh"), "echo 'the 0.0.1 installer'\n").expect("an asset");
    release.host.attach(&earlier);
    release.host.latest_is("0.0.1");
    "0.0.1".to_string()
}

#[test]
fn while_the_assets_upload_the_latest_release_is_still_the_one_before_it() {
    let Some(release) = Release::signed() else { return };
    let tag = release.tag();
    release.host.tag_is_pushed(&tag);
    let earlier = an_earlier_release_is_latest(&release);
    release.host.holds_uploads(true);

    let file = release.token_file(0o600);
    let mut command = Command::new("sh");
    command
        .arg(release.root.join("ops/publish-release.sh"))
        .env_remove("RESOLUTE_GITHUB_TOKEN")
        .env_remove("RESOLUTE_RELEASE_BASE_URL")
        .env("RESOLUTE_GITHUB_TOKEN_FILE", &file)
        .env("RESOLUTE_GITHUB_API", release.host.api_url())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    release.host.trusted_by(&mut command);
    let child = command.spawn().expect("the publish starts");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !release.calls().iter().any(|(method, path)| method == "POST" && path == "/repos/Freedom-LLM/Resolute/releases") {
        assert!(std::time::Instant::now() < deadline, "the publish never created the release: {:#?}", release.calls());
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let latest_then = from_latest(&release.host, &release.root, "latest.txt");
    let installer_then = from_latest(&release.host, &release.root, "install.sh");
    let artifact_then = from_latest(&release.host, &release.root, &format!("resolute-{tag}-x86_64-linux-musl"));
    release.host.lets_uploads_go();
    let out = child.wait_with_output().expect("the publish finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "the control failed: the held publish did not finish once let go: {said}");

    assert_eq!(
        latest_then.as_deref().map(str::trim),
        Some(earlier.as_str()),
        "between creating the release and its first upload, latest/download/latest.txt was not still {earlier}, so an installer then read a release whose assets were not there"
    );
    assert_eq!(
        installer_then.as_deref(),
        Some("echo 'the 0.0.1 installer'\n"),
        "between creating the release and its first upload, the one-command install did not still fetch the {earlier} installer"
    );
    assert!(artifact_then.is_none(), "the new release's binary was served as the latest before it was published");
    assert_eq!(release.host.latest(), release.version, "once published, the new release is not the latest: {said}");
    assert_eq!(
        from_latest(&release.host, &release.root, "latest.txt").as_deref().map(str::trim),
        Some(release.version.as_str()),
        "once published, latest/download/latest.txt does not name the new release"
    );
}

#[test]
fn an_upload_that_fails_publishes_nothing_and_leaves_no_draft() {
    let Some(release) = Release::signed() else { return };
    let tag = release.tag();
    release.host.tag_is_pushed(&tag);
    let earlier = an_earlier_release_is_latest(&release);
    release.host.fails_the_upload_of(&format!("resolute-{tag}-x86_64-linux-musl.minisig"));
    let (ok, out) = release.publish_with_file(&[]);
    assert!(!ok, "a publish whose upload failed reported success: {out}");
    assert!(
        out.contains("GitHub answered 500 uploading") && out.contains("The draft was deleted, so nothing was published and the latest release is unchanged"),
        "{out}"
    );
    assert!(release.host.releases_recorded().is_empty(), "a failed publish left a release behind: {:#?}", release.host.releases_recorded());
    assert_eq!(release.host.latest(), earlier, "a failed publish moved the latest release");
    assert!(
        !release.calls().iter().any(|(method, path)| method == "PATCH" && path.starts_with("/repos/")),
        "a failed publish still published the draft: {:#?}",
        release.calls()
    );
}

#[test]
fn a_draft_left_by_a_publish_that_did_not_finish_is_named_and_not_doubled() {
    let Some(release) = Release::signed() else { return };
    let tag = release.tag();
    release.host.tag_is_pushed(&tag);
    let file = release.token_file(0o600);
    let mut left = Command::new("curl");
    left.args(["-fsS", "--proto", "=https", "-X", "POST", "-H", "Content-Type: application/json", "--data"])
        .arg(format!("{{\"tag_name\": \"{tag}\", \"draft\": true}}"))
        .arg(format!("{}/repos/Freedom-LLM/Resolute/releases", release.host.api_url()));
    release.host.trusted_by(&mut left);
    let (ok, said) = run(&mut left);
    assert!(ok, "the control failed: a leftover draft could not be made: {said}");
    let before = release.calls().len();
    let (ok, out) = release.publish(&[("RESOLUTE_GITHUB_TOKEN_FILE", file.to_str().unwrap())], &[]);
    assert!(!ok, "a publish went ahead beside a draft left for the same tag: {out}");
    assert!(
        out.contains(&format!("A draft release for {tag} is already on Freedom-LLM/Resolute")) && out.contains("Delete that draft"),
        "{out}"
    );
    assert!(
        !release.calls()[before..].iter().any(|(method, _)| method == "POST"),
        "a second release was created beside the leftover draft: {:#?}",
        &release.calls()[before..]
    );
}

#[test]
fn a_release_older_than_one_already_published_is_not_made_the_latest() {
    let Some(release) = Release::signed() else { return };
    let tag = release.tag();
    let published_releases = release.root.join("github/api/releases");
    std::fs::create_dir_all(&published_releases).expect("the stand-in's releases");
    let newer = format!("v{}.0.0", resolute::update::Version::current().major + 1);
    std::fs::write(
        published_releases.join(format!("{newer}.json")),
        serde_json::json!({"id": 990000, "tag_name": newer, "name": format!("Resolute {newer}"), "make_latest": "true", "draft": false, "repository": "Freedom-LLM/Resolute", "assets": []}).to_string(),
    )
    .expect("a newer published release");
    release.host.tag_is_pushed(&tag);
    let (ok, out) = release.publish_with_file(&[]);
    assert!(ok, "{out}");
    let published = release.host.api_requests().into_iter().rfind(|call| call["method"] == "PATCH").expect("the draft was published");
    assert_eq!(
        published["sent"]["make_latest"], "false",
        "{tag} was made the latest release while {newer} is already published, so every new install resolving latest gets the older one: {published}"
    );
    assert!(out.contains(&newer), "the publisher is not told which newer release kept the latest: {out}");
}

#[test]
fn an_asset_github_stores_under_another_name_publishes_nothing() {
    let Some(release) = Release::signed() else { return };
    let tag = release.tag();
    let tilde = match release.version.split_once('-') {
        Some((core, pre)) => format!("{core}~{pre}"),
        None => format!("{}~rc1", release.version),
    };
    for staged in [format!("resolute_{}-1_amd64.deb", tilde.to_lowercase()), format!("resolute-{tilde}-1.x86_64.rpm")] {
        let dist = release.root.join("dist");
        std::fs::write(dist.join(&staged), "stand-in").expect("a package named the way GitHub rewrites");
        let (ok, out) = run(Command::new("sh").arg("-c").arg(format!("sha256sum '{staged}' > '{staged}.sha256'")).current_dir(&dist));
        assert!(ok, "the control failed: a checksum could not be written: {out}");
        let (ok, out) = run(Command::new("sh")
            .arg(release.root.join("ops/sign-release.sh"))
            .env_remove("RESOLUTE_RELEASE_BASE_URL")
            .env("RESOLUTE_SECRET_KEY", release.root.join("test.key")));
        assert!(
            !ok && out.contains(&format!("holds {staged}, which is not an artifact of {}", release.version)),
            "the signer took {staged}, whose name GitHub rewrites, so its .sha256 and the pages would name a file the release does not have: {out}"
        );
        for gone in [staged.clone(), format!("{staged}.sha256")] {
            std::fs::remove_file(dist.join(gone)).expect("the staged package is removed");
        }
    }
    for name in ["resolute_9.9.9~rc1-1_amd64.deb", "resolute_9.9.9~rc1-1_amd64.deb.minisig", "resolute_9.9.9~rc1-1_amd64.deb.sha256"] {
        std::fs::write(release.folder().join(name), "stand-in").expect("an asset named the way GitHub rewrites");
    }
    release.host.renames_special_characters(true);
    release.host.tag_is_pushed(&tag);
    let (ok, out) = release.publish_with_file(&[]);
    assert!(!ok, "a release whose asset GitHub stored under another name was published: {out}");
    assert!(
        out.contains("under the name resolute_9.9.9.rc1-1_amd64.deb") && out.contains("The draft was deleted"),
        "the refusal does not name the rewritten asset or does not say nothing was published: {out}"
    );
}

#[test]
fn a_replacement_github_stores_under_another_name_is_deleted_before_the_replace_stops() {
    let Some(release) = Release::signed() else { return };
    let tag = release.tag();
    release.host.tag_is_pushed(&tag);
    let (ok, out) = release.publish_with_file(&[]);
    assert!(ok, "the control failed: the first publish did not finish: {out}");
    let staged = "resolute_9.9.9~rc1-1_amd64.deb";
    for name in [staged.to_string(), format!("{staged}.minisig"), format!("{staged}.sha256")] {
        std::fs::write(release.folder().join(name), "stand-in").expect("an asset named the way GitHub rewrites");
    }
    release.host.renames_special_characters(true);
    let before = release.host.release_assets(&tag);
    let (ok, out) = release.publish_with_file(&["--replace-assets"]);
    assert!(!ok, "a replacement GitHub stored under another name went on as if replaced: {out}");
    assert!(out.contains("under the name resolute_9.9.9.rc1-1_amd64.deb.replacing"), "the refusal does not name the rewritten asset: {out}");
    let left: Vec<String> = release.host.release_assets(&tag).into_iter().filter(|name| !before.contains(name)).collect();
    assert!(left.is_empty(), "the replace stopped and left the wrongly named asset on the release, where the page lists it beside the real ones: {left:?} {out}");
    assert!(out.contains("deleted"), "the publisher is not told the wrongly named asset was taken off again: {out}");
}
