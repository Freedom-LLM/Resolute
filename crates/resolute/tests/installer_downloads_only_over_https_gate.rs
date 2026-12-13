#[path = "common/reads.rs"]
mod reads;

#[path = "common/release_host.rs"]
mod release_host;

#[path = "common/enforcement.rs"]
mod enforcement;

use std::path::{Path, PathBuf};
use std::process::Command;

use release_host::ReleaseHost;

fn installer() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("install/install.sh")
}

fn script() -> String {
    reads::must_read(&installer())
}

fn scheme_test() -> String {
    let text = script();
    let start = text
        .find("over_https() {")
        .expect("the installer carries a scheme test");
    let body = &text[start..];
    let end = body.find("\n}").expect("the scheme test closes") + 2;
    body[..end].to_string()
}

fn ask(url: &str) -> bool {
    let out = Command::new("sh")
        .arg("-c")
        .arg(format!(
            "{}\nif over_https \"$1\"; then echo yes; else echo no; fi",
            scheme_test()
        ))
        .arg("sh")
        .arg(url)
        .output()
        .expect("sh did not run");
    match String::from_utf8_lossy(&out.stdout).trim() {
        "yes" => true,
        "no" => false,
        other => panic!("the installer's own scheme test answered `{other}` for `{url}`"),
    }
}

#[test]
fn the_installers_own_scheme_test_admits_https_and_nothing_else() {
    assert!(
        script().contains("over_https() {"),
        "the installer carries no scheme test, so the assertions below run against \
         nothing"
    );
    for admitted in [
        "https://example.test/resolute",
        "https://example.test:8443/resolute/latest.txt",
    ] {
        assert!(ask(admitted), "`{admitted}` is refused");
    }
    for refused in [
        "http://example.test/resolute",
        "HTTPS://example.test/resolute",
        "ftp://example.test/resolute",
        "file:///etc/passwd",
        "//example.test/resolute",
        "example.test/resolute",
    ] {
        assert!(
            !ask(refused),
            "`{refused}` is fetched, so a release location that is not HTTPS is \
             downloaded, verified and installed"
        );
    }
}

#[test]
fn every_download_the_installer_makes_asks_first_and_refuses_a_plain_redirect() {
    let text = script();
    let joined = text.replace("\\\n", " ");

    for helper in ["fetch() {", "fetch_quiet() {", "download() {"] {
        let body = joined
            .split(helper)
            .nth(1)
            .unwrap_or_else(|| panic!("the installer has no `{helper}` helper"));
        let body = &body[..body.find("\n}").expect("the helper closes")];
        assert!(
            body.contains("over_https"),
            "a download helper fetches a location it never tested the scheme of:\n{body}"
        );
        for line in body
            .lines()
            .filter(|line| line.trim_start().starts_with("wget"))
        {
            assert!(
                line.contains("--https-only"),
                "a wget download follows a redirect off HTTPS:\n{line}"
            );
        }
        for line in body
            .lines()
            .filter(|line| line.trim_start().starts_with("curl"))
        {
            assert!(
                line.contains("--proto '=https'"),
                "a curl download follows a redirect off HTTPS:\n{line}"
            );
            assert!(
                line.contains("--proto-redir '=https'") && line.contains("--max-redirs"),
                "a curl download follows redirects without being held to HTTPS and a bound on hops:\n{line}"
            );
        }
    }
}

#[test]
fn control_the_walk_finds_the_download_lines_it_is_asserting_over() {
    let text = script();
    let downloads = text
        .lines()
        .filter(|line| {
            let line = line.trim_start();
            line.starts_with("wget") || line.starts_with("curl")
        })
        .count();
    assert_eq!(
        downloads, 2,
        "the installer makes a number of downloads this walk was not written \
         against, so it can assert over some of them and pass"
    );
}

fn tools_only(dir: &Path, downloader: &str) -> bool {
    let half = format!("the installer's downloads with {downloader} alone on PATH");
    let run = "this gate on a host with curl and GNU wget in /usr/bin or /bin";
    std::fs::create_dir_all(dir).expect("a directory of tools");
    for tool in [downloader, "sed", "tail", "tr", "cat", "rm", "sh"] {
        let Some(found) = ["/usr/bin", "/bin"]
            .iter()
            .map(|at| Path::new(at).join(tool))
            .find(|path| path.is_file())
        else {
            enforcement::stood_down(&half, Some(&format!("{tool} is not in /usr/bin or /bin on this host")), run);
            return false;
        };
        let _ = std::fs::remove_file(dir.join(tool));
        std::os::unix::fs::symlink(found, dir.join(tool)).expect("a tool linked in");
    }
    if downloader == "wget" {
        let help = Command::new(dir.join("wget")).arg("--help").output().map(|out| String::from_utf8_lossy(&out.stdout).into_owned()).unwrap_or_default();
        if !help.contains("--max-redirect") {
            enforcement::stood_down(&half, Some("the wget on this host is not GNU wget (its help names no --max-redirect), and the installer refuses any other"), run);
            return false;
        }
    }
    true
}

fn fetch_with(downloader: &str, host: &ReleaseHost, work: &Path, url: &str) -> Option<(bool, String, PathBuf)> {
    let tools = work.join(format!("only-{downloader}"));
    if !tools_only(&tools, downloader) {
        return None;
    }
    let landed = work.join(format!("landed-by-{downloader}"));
    let _ = std::fs::remove_file(&landed);
    let mut command = Command::new(tools.join("sh"));
    command
        .arg("-c")
        .arg(format!(
            "RESOLUTE_INSTALL_SOURCED=1 . '{}'\nfetch \"$1\" \"$2\"\n",
            installer().display()
        ))
        .arg("sh")
        .arg(url)
        .arg(&landed)
        .env_clear()
        .env("PATH", &tools)
        .env("HOME", work)
        .env("RESOLUTE_BASE_URL", host.base_url());
    host.trusted_by(&mut command);
    let out = command.output().expect("sh did not run the installer's fetch");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    Some((out.status.success(), said, landed))
}

struct Hosted {
    host: ReleaseHost,
    work: PathBuf,
}

impl Hosted {
    fn new(tag: &str) -> Hosted {
        let work = resolute::storage::scratch::root().join(format!("installer-https-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&work);
        let release = work.join("v9.9.9");
        std::fs::create_dir_all(&release).expect("a release folder");
        std::fs::write(release.join("latest.txt"), "9.9.9\n").expect("an asset");
        std::fs::write(release.join("resolute-v9.9.9-x86_64-linux-musl"), "the release's bytes\n").expect("an asset");
        let host = ReleaseHost::serve(&work.join("github"));
        host.attach(&release);
        host.latest_is("9.9.9");
        Hosted { host, work }
    }

    fn latest(&self) -> String {
        format!("{}/latest/download/resolute-v9.9.9-x86_64-linux-musl", self.host.base_url())
    }
}

impl Drop for Hosted {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.work);
    }
}

#[test]
fn control_both_downloaders_follow_githubs_redirects_to_the_bytes() {
    let hosted = Hosted::new("follows");
    let mut fetched = 0;
    for downloader in ["curl", "wget"] {
        let Some((ok, said, landed)) = fetch_with(downloader, &hosted.host, &hosted.work, &hosted.latest()) else { continue };
        fetched += 1;
        assert!(ok, "with {downloader}, the installer could not fetch through GitHub's two redirects: {said}");
        assert_eq!(
            reads::must_read(&landed),
            "the release's bytes\n",
            "with {downloader}, what landed is not the asset"
        );
    }
    assert_eq!(
        hosted.host.requests().iter().filter(|line| line.starts_with("objects 200 ")).count(),
        fetched,
        "the bytes did not come from the host the redirects lead to: {:#?}",
        hosted.host.requests()
    );
}

#[test]
fn a_redirect_off_https_is_abandoned_by_both_downloaders_and_named() {
    let hosted = Hosted::new("plain");
    hosted.host.redirects_off_https(true);
    let refused = format!("{}/objects/v9.9.9/resolute-v9.9.9-x86_64-linux-musl", hosted.host.plain_origin());
    for downloader in ["curl", "wget"] {
        let Some((ok, said, landed)) = fetch_with(downloader, &hosted.host, &hosted.work, &hosted.latest()) else { continue };
        assert!(!ok, "with {downloader}, a redirect to plain http was followed: {said}");
        assert!(
            said.contains(&format!("was redirected to {refused}, which is not HTTPS")),
            "with {downloader}, the refusal does not name the address it would not follow: {said}"
        );
        assert!(
            said.contains("report it to whoever publishes") && said.contains("RESOLUTE_BASE_URL"),
            "with {downloader}, the refusal does not say who repairs it: {said}"
        );
        assert!(
            reads::absent_or_read(&landed).is_empty(),
            "with {downloader}, the plain http bytes were written where the installer reads the download"
        );
    }
    assert!(
        !hosted.host.served_plain(),
        "a downloader fetched over plain http before the installer refused: {:#?}",
        hosted.host.requests()
    );
}

#[test]
fn a_release_location_that_redirects_for_ever_is_left_after_a_bounded_number_of_hops() {
    let hosted = Hosted::new("loop");
    hosted.host.redirects_for_ever(true);
    for (downloader, reason) in [("curl", "Maximum (5) redirects followed"), ("wget", "redirected more than 5 times")] {
        let before = hosted.host.requests().len();
        let Some((ok, said, _)) = fetch_with(downloader, &hosted.host, &hosted.work, &hosted.latest()) else { continue };
        let hops = hosted.host.requests().len() - before;
        assert!(!ok, "with {downloader}, a redirect loop ended in a download: {said}");
        assert!(
            said.contains("Download failed") && said.contains(reason),
            "with {downloader}, the loop's refusal does not say why the download failed (`{reason}`): {said}"
        );
        assert!(
            (2..=6).contains(&hops),
            "with {downloader}, a redirect loop was asked {hops} times; the installer follows at most five redirects: {:#?}",
            hosted.host.requests()
        );
    }
}

#[test]
fn gnu_wget_on_its_own_follows_a_redirect_off_https_so_the_installer_follows_each_hop_itself() {
    let hosted = Hosted::new("bare-wget");
    hosted.host.redirects_off_https(true);
    let tools = hosted.work.join("only-wget");
    if !tools_only(&tools, "wget") {
        return;
    }
    let mut command = Command::new(tools.join("wget"));
    command
        .args(["-q", "--https-only", "-O", "-"])
        .arg(hosted.latest())
        .env_clear()
        .env("HOME", &hosted.work);
    hosted.host.trusted_by(&mut command);
    let out = command.output().expect("wget runs");
    assert!(
        out.status.success() && hosted.host.served_plain(),
        "GNU wget with --https-only no longer follows a redirect off HTTPS, so the installer's own hop loop is no longer what stands between a redirect and plain http. Exit {:?}: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    let installer = script();
    assert!(
        installer.contains("--max-redirect=0"),
        "the installer lets wget follow redirects itself, which this row shows it does off HTTPS"
    );
}

#[test]
fn a_download_that_fails_says_why_with_both_downloaders() {
    let hosted = Hosted::new("why");
    let missing = format!("{}/download/v9.9.9/resolute-v9.9.9-aarch64-linux-musl", hosted.host.base_url());
    for (downloader, reason) in [("curl", "curl: (22) The requested URL returned error: 404"), ("wget", "the server answered HTTP/1.0 404 Not Found")] {
        let Some((ok, said, _)) = fetch_with(downloader, &hosted.host, &hosted.work, &missing) else { continue };
        assert!(!ok, "with {downloader}, an asset the release does not have was downloaded: {said}");
        assert!(
            said.contains(&format!("Download failed: {missing} ({reason})")),
            "with {downloader}, a 404 ends without saying it was a 404: {said}"
        );
    }

    let distrusted = hosted.work.join("distrusted");
    std::fs::create_dir_all(&distrusted).expect("a directory");
    let other = distrusted.join("other.pem");
    let made = Command::new("openssl")
        .args(["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj", "/CN=someone-else", "-keyout"])
        .arg(distrusted.join("other-key.pem"))
        .arg("-out")
        .arg(&other)
        .output()
        .expect("openssl runs");
    assert!(made.status.success(), "the control failed: a second certificate could not be made");
    std::fs::write(distrusted.join("wgetrc"), format!("ca_certificate = {}\n", other.display())).expect("a wgetrc trusting only another certificate");
    for (downloader, reason) in [("curl", "curl: (60)"), ("wget", "could not verify the server's certificate")] {
        let tools = hosted.work.join(format!("only-{downloader}"));
        if !tools_only(&tools, downloader) {
            continue;
        }
        let out = Command::new(tools.join("sh"))
            .arg("-c")
            .arg(format!("RESOLUTE_INSTALL_SOURCED=1 . '{}'\nfetch \"$1\" \"$2\"\n", installer().display()))
            .arg("sh")
            .arg(hosted.latest())
            .arg(hosted.work.join("never-landed"))
            .env_clear()
            .env("PATH", &tools)
            .env("HOME", &hosted.work)
            .env("WGETRC", distrusted.join("wgetrc"))
            .env("CURL_CA_BUNDLE", &other)
            .output()
            .expect("sh did not run the installer's fetch");
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(!out.status.success(), "with {downloader}, a certificate nobody trusts was accepted: {said}");
        assert!(said.contains(reason), "with {downloader}, a certificate failure ends without saying so (`{reason}`): {said}");
    }
}

#[test]
fn a_relative_redirect_is_followed_on_the_origin_that_sent_it() {
    let hosted = Hosted::new("relative");
    hosted.host.redirects_relatively(true);
    for downloader in ["curl", "wget"] {
        let Some((ok, said, landed)) = fetch_with(downloader, &hosted.host, &hosted.work, &hosted.latest()) else { continue };
        assert!(ok, "with {downloader}, a redirect to /releases/hop/... on the same https origin was refused: {said}");
        assert!(!said.contains("which is not HTTPS"), "with {downloader}, a relative redirect was called not HTTPS: {said}");
        assert_eq!(reads::must_read(&landed), "the release's bytes\n", "with {downloader}, what landed is not the asset");
    }
    assert!(hosted.host.asked_for("/releases/hop/v9.9.9/resolute-v9.9.9-x86_64-linux-musl"), "the relative hop was never taken: {:#?}", hosted.host.requests());
}

fn resolve_with(downloader: &str, host: &ReleaseHost, work: &Path, asked: &str) -> Option<(bool, String)> {
    resolve_at(downloader, host, work, asked, &host.base_url())
}

fn resolve_at(downloader: &str, host: &ReleaseHost, work: &Path, asked: &str, base: &str) -> Option<(bool, String)> {
    let tools = work.join(format!("only-{downloader}"));
    if !tools_only(&tools, downloader) {
        return None;
    }
    let Some(mktemp) = ["/usr/bin", "/bin"].iter().map(|at| Path::new(at).join("mktemp")).find(|path| path.is_file()) else {
        enforcement::stood_down(
            &format!("the installer resolving latest with {downloader} alone on PATH"),
            Some("mktemp is not in /usr/bin or /bin on this host, and resolve_version makes its temporary file with it"),
            "this gate on a host with curl, GNU wget and mktemp in /usr/bin or /bin",
        );
        return None;
    };
    let _ = std::fs::remove_file(tools.join("mktemp"));
    std::os::unix::fs::symlink(mktemp, tools.join("mktemp")).expect("a tool linked in");
    let mut command = Command::new(tools.join("sh"));
    command
        .arg("-c")
        .arg(format!("RESOLUTE_INSTALL_SOURCED=1 . '{}'\nVERSION='{asked}'\nresolve_version\n", installer().display()))
        .env_clear()
        .env("PATH", &tools)
        .env("HOME", work)
        .env("TMPDIR", work)
        .env("RESOLUTE_BASE_URL", base);
    host.trusted_by(&mut command);
    let out = command.output().expect("sh did not run the installer's resolve_version");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    Some((out.status.success(), said))
}

#[test]
fn a_release_location_that_is_not_public_is_said_to_be_unpublished_not_to_need_a_version() {
    let hosted = Hosted::new("unpublished");
    hosted.host.unpublished(true);
    let mut ran = 0;
    for downloader in ["curl", "wget"] {
        let Some((ok, said)) = resolve_with(downloader, &hosted.host, &hosted.work, "latest") else { continue };
        ran += 1;
        assert!(!ok, "with {downloader}, latest resolved against a release location that answers 404 to everything: {said}");
        assert!(
            said.contains("answered 404 at its first address: this release is not published for anonymous download")
                && said.contains("Ask the Resolute maintainer to make the repository public and publish the release assets")
                && said.contains("or install from source")
                && said.contains("RESOLUTE_VERSION=v<version> on the sh side of the pipe")
                && said.contains("Nothing was installed."),
            "with {downloader}, an unpublished release location is not said to be unpublished, with who repairs it: {said}"
        );
        assert!(!said.contains("Set RESOLUTE_VERSION explicitly"), "with {downloader}, the refusal blames a missing version: {said}");
    }
    if ran == 0 {
        return;
    }
    assert!(
        !hosted.host.requests().is_empty() && hosted.host.requests().iter().all(|line| line.starts_with("github 404 ")),
        "the stand-in's unpublished mode answered something other than a bare 404: {:#?}",
        hosted.host.requests()
    );
}

#[test]
fn a_latest_release_without_latest_txt_is_said_to_lack_it() {
    let hosted = Hosted::new("no-latest-txt");
    let bare = hosted.work.join("v9.9.10");
    std::fs::create_dir_all(&bare).expect("a release folder");
    std::fs::write(bare.join("resolute-v9.9.10-x86_64-linux-musl"), "bytes\n").expect("an asset");
    hosted.host.attach(&bare);
    hosted.host.latest_is("9.9.10");
    let missing = format!("{}/download/v9.9.10/latest.txt", hosted.host.base_url());
    let mut ran = 0;
    for downloader in ["curl", "wget"] {
        let Some((ok, said)) = resolve_with(downloader, &hosted.host, &hosted.work, "latest") else { continue };
        ran += 1;
        assert!(!ok, "with {downloader}, latest resolved from a release with no latest.txt: {said}");
        assert!(
            said.contains("has no latest.txt among its assets") && said.contains(&format!("was redirected to {missing}, which answered 404")),
            "with {downloader}, a latest release without latest.txt is not named as one: {said}"
        );
        assert!(!said.contains("not published for anonymous download"), "with {downloader}, a published release was called unpublished: {said}");
    }
    if ran == 0 {
        return;
    }
    assert!(
        hosted.host.asked_for("/releases/latest/download/latest.txt") && hosted.host.asked_for("/releases/download/v9.9.10/latest.txt"),
        "the installer did not ask the latest release for latest.txt and follow its redirect, so the rows above measured nothing: {:#?}",
        hosted.host.requests()
    );
}

#[test]
fn control_a_version_named_on_purpose_needs_no_latest_txt() {
    let hosted = Hosted::new("named");
    hosted.host.unpublished(true);
    let mut ran = 0;
    for downloader in ["curl", "wget"] {
        let Some((ok, said)) = resolve_with(downloader, &hosted.host, &hosted.work, "0.8.2") else { continue };
        ran += 1;
        assert!(ok && said.trim() == "v0.8.2", "with {downloader}, a version named with RESOLUTE_VERSION did not resolve to itself: {said}");
    }
    if ran == 0 {
        return;
    }
    assert!(hosted.host.requests().is_empty(), "a named version asked the release location for latest: {:#?}", hosted.host.requests());
}

#[test]
fn a_latest_that_could_not_be_read_for_another_reason_says_why_and_how_to_name_a_version() {
    let hosted = Hosted::new("unreachable");
    let closed = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a port to close");
    let port = closed.local_addr().expect("an address").port();
    drop(closed);
    let base = format!("https://127.0.0.1:{port}/releases");
    let mut ran = 0;
    for (downloader, reason) in [("curl", "(curl: (7)"), ("wget", "(wget could not reach the server")] {
        let Some((ok, said)) = resolve_at(downloader, &hosted.host, &hosted.work, "latest", &base) else { continue };
        ran += 1;
        assert!(!ok, "with {downloader}, latest resolved from a port nothing listens on: {said}");
        assert!(
            said.contains(&format!("Could not determine the latest Resolute version from {base}/latest/download/latest.txt {reason}")),
            "with {downloader}, a latest.txt that could not be fetched does not say why: {said}"
        );
        assert!(
            said.contains("name it with RESOLUTE_VERSION=v<version> on the sh side of the pipe") && said.contains("Nothing was installed."),
            "with {downloader}, the refusal does not say how to name a version from a piped install: {said}"
        );
        assert!(!said.contains("Set RESOLUTE_VERSION explicitly"), "with {downloader}, the refusal keeps the old wording: {said}");
    }
    assert!(ran > 0 || !enforcement::required(), "the control failed: neither downloader was measured against the closed port")
}
