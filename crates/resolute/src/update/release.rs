use sha2::Digest;

pub const LARGEST_RELEASE_BYTES: usize = 256 * 1024 * 1024;

pub fn compiled_location() -> Option<String> {
    location_from(option_env!("RESOLUTE_RELEASE_BASE_URL"))
}

pub fn location_from(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim().trim_end_matches('/');
    (trimmed.starts_with("https://") && trimmed.len() > "https://".len()).then(|| trimmed.to_string())
}

pub fn this_target() -> &'static str {
    option_env!("RESOLUTE_BUILD_TARGET").unwrap_or("unknown")
}

pub fn artifact_for(version: &str, target: &str) -> Option<String> {
    split(version)?;
    let platform = match target {
        "x86_64-unknown-linux-musl" => "x86_64-linux-musl",
        "aarch64-unknown-linux-musl" => "aarch64-linux-musl",
        "x86_64-unknown-linux-gnu" => "x86_64-linux-gnu",
        "aarch64-unknown-linux-gnu" => "aarch64-linux-gnu",
        _ => return None,
    };
    Some(format!("resolute-v{}-{platform}", version.trim_start_matches('v')))
}

pub fn as_printed(text: &str) -> String {
    text.trim().chars().filter(|c| !c.is_control()).take(80).collect()
}

pub fn signed_comment(artifact: &str) -> String {
    format!("Resolute {artifact}")
}

pub fn download_url(base: &str, version: &str, artifact: &str) -> String {
    format!("{base}/download/v{}/{artifact}", version.trim_start_matches('v'))
}

fn split(raw: &str) -> Option<(super::Version, Option<String>)> {
    let trimmed = raw.trim().trim_start_matches('v');
    if trimmed.is_empty() || !trimmed.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+')) || trimmed.ends_with(['-', '+']) {
        return None;
    }
    let core = super::Version::parse(trimmed)?;
    let pre = trimmed.split('+').next().unwrap_or("").split_once('-').map(|(_, pre)| pre.to_ascii_lowercase());
    Some((core, pre.filter(|pre| !pre.is_empty())))
}

fn prerelease_order(a: &str, b: &str) -> std::cmp::Ordering {
    let number = |text: &str| -> (String, Option<u64>) {
        let stem = text.trim_end_matches(|c: char| c.is_ascii_digit());
        let digits = text.strip_prefix(stem).unwrap_or("");
        (stem.to_string(), digits.parse().ok())
    };
    let (stem_a, n_a) = number(a);
    let (stem_b, n_b) = number(b);
    stem_a.cmp(&stem_b).then(n_a.cmp(&n_b)).then(a.cmp(b))
}

pub fn is_newer(candidate: &str, current: &str) -> Option<bool> {
    let (core_new, pre_new) = split(candidate)?;
    let (core_now, pre_now) = split(current)?;
    Some(match core_new.cmp(&core_now) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => match (pre_new, pre_now) {
            (None, Some(_)) => true,
            (Some(new), Some(now)) => prerelease_order(&new, &now) == std::cmp::Ordering::Greater,
            _ => false,
        },
    })
}

pub trait Source {
    fn read_text(&mut self, url: &str) -> Result<String, String>;
    fn read_bytes(&mut self, url: &str) -> Result<Vec<u8>, String>;
}

pub struct Https;

impl Https {
    fn download(url: &str, within: std::time::Duration) -> Result<Vec<u8>, String> {
        if !url.starts_with("https://") {
            return Err(format!(
                "{url} is not an https address, and a release is only fetched over https. The Resolute maintainer must repair the published release address or assets before the operator retries."
            ));
        }
        let mut builder = crate::security::outbound::a_client_that_stays_where_it_was_sent()
            .timeout(within);
        if let Some(path) = std::env::var_os("SSL_CERT_FILE") {
            let pem = std::fs::read(&path).map_err(|why| {
                format!(
                    "The release TLS root at {} could not be read: {why}. The operator must fix or unset SSL_CERT_FILE before retrying.",
                    std::path::Path::new(&path).display()
                )
            })?;
            let certificates = reqwest::Certificate::from_pem_bundle(&pem)
                .map_err(|why| format!("The release TLS roots are not certificates: {why}. The operator must fix or unset SSL_CERT_FILE before retrying."))?;
            if certificates.is_empty() {
                return Err("The release TLS roots contain no certificates. The operator must fix or unset SSL_CERT_FILE before retrying.".into());
            }
            for certificate in certificates {
                builder = builder.add_root_certificate(certificate);
            }
        }
        let client = builder
            .build()
            .map_err(|why| format!("The HTTP client could not be built: {why}. The operator should check connectivity and TLS trust, then retry; the Resolute maintainer must repair an unavailable release host."))?;
        let asked = url.to_string();
        release_block_on(async move {
            let timed_url = asked.clone();
            tokio::time::timeout(within, async move {
            let (mut answer, url) =
                follow_https_redirects_for_signed_release_assets(&client, asked.clone()).await?;
            let status = answer.status().as_u16();
            if status == 404 {
                return Err(match url == asked {
                    true => format!("{url} answered 404."),
                    false => format!("{url}{ANSWERED_404_AFTER_A_REDIRECT_FROM}{asked}."),
                });
            }
            if status != 200 {
                return Err(format!("{url} answered {status}. The Resolute maintainer must repair the published release address or assets before the operator retries."));
            }
            let mut body = Vec::new();
            while let Some(chunk) = answer
                .chunk()
                .await
                .map_err(|why| format!("{url} stopped part way: {why}. The operator should check connectivity and TLS trust, then retry; the Resolute maintainer must repair an unavailable release host."))?
            {
                if body.len() + chunk.len() > LARGEST_RELEASE_BYTES {
                    return Err(format!(
                        "{url} is larger than {} MB, and no release is. The Resolute maintainer must repair the published release address or assets before the operator retries.",
                        LARGEST_RELEASE_BYTES / (1024 * 1024)
                    ));
                }
                body.extend_from_slice(&chunk);
            }
            Ok(body)
            }).await.map_err(|_| format!("{timed_url} did not finish its release fetch within {} seconds. The operator should check connectivity and TLS trust, then retry.", within.as_secs()))?
        }).map_err(|why| format!("The release check could not run: {why}. The operator should inspect `resolute doctor` and retry after repairing the reported problem."))?
    }
}

async fn follow_https_redirects_for_signed_release_assets(
    client: &reqwest::Client,
    mut url: String,
) -> Result<(reqwest::Response, String), String> {
    for followed in 0..=5 {
        let answer = client
            .get(&url)
            .send()
            .await
            .map_err(|why| format!("{url} did not answer: {why}. The operator should check connectivity and TLS trust, then retry; the Resolute maintainer must repair an unavailable release host."))?;
        if !answer.status().is_redirection() {
            return Ok((answer, url));
        }
        let address = answer.headers().get(reqwest::header::LOCATION)
            .and_then(|location| location.to_str().ok())
            .ok_or_else(|| format!("{url} redirected without a readable Location address. The Resolute maintainer must repair the published release redirect. Nothing was installed."))?;
        if !address.starts_with("https://") || reqwest::Url::parse(address).is_err() {
            return Err(format!(
                "The release redirect to {address} was not followed: only an absolute https:// address is accepted. The Resolute maintainer must repair the published release redirect. Nothing was installed."
            ));
        }
        if followed == 5 {
            return Err(format!(
                "The release redirect to {address} was not followed after five redirects. The Resolute maintainer must repair the published release redirect. Nothing was installed."
            ));
        }
        url = address.to_string();
    }
    unreachable!()
}

impl Source for Https {
    fn read_text(&mut self, url: &str) -> Result<String, String> {
        String::from_utf8(Https::download(url, std::time::Duration::from_secs(if url.ends_with("/latest.txt") { 20 } else { 300 }))?).map_err(|_| format!("{url} is not text. The Resolute maintainer must repair the published release address or assets before the operator retries."))
    }

    fn read_bytes(&mut self, url: &str) -> Result<Vec<u8>, String> {
        Https::download(url, std::time::Duration::from_secs(300))
    }
}

const ANSWERED_404: &str = " answered 404.";

const ANSWERED_404_AFTER_A_REDIRECT_FROM: &str = " answered 404 after a redirect from ";

fn not_published_for_anonymous_download(said: String) -> String {
    if said.ends_with(ANSWERED_404) {
        return format!("{said} This release is not published for anonymous download. Ask the Resolute maintainer to make the repository public and publish the release assets, then try again, or install from source. Nothing was installed.");
    }
    if said.contains(ANSWERED_404_AFTER_A_REDIRECT_FROM) {
        return format!("{said} The latest release has no latest.txt asset; the Resolute maintainer must publish it. To install a named version meanwhile, run the installer with RESOLUTE_VERSION=v<version> on the sh side of the pipe. Nothing was installed.");
    }
    said
}

fn not_among_the_assets(said: String, artifact: &str, version: &str) -> String {
    match said.ends_with(ANSWERED_404) || said.contains(ANSWERED_404_AFTER_A_REDIRECT_FROM) {
        true => format!("{said} {artifact} is not among the assets of release v{}; the Resolute maintainer must publish it, or install from source. Nothing was installed.", version.trim_start_matches('v')),
        false => said,
    }
}

pub fn latest(source: &mut dyn Source, base: &str) -> Result<String, String> {
    let url = format!("{base}/latest/download/latest.txt");
    let said = source.read_text(&url).map_err(not_published_for_anonymous_download)?;
    let version = said.trim().trim_start_matches('v').to_string();
    if split(&version).is_none() {
        return Err(format!("{url} does not name a version: \"{}\". The Resolute maintainer must repair the published release address or assets before the operator retries.", as_printed(&said)));
    }
    Ok(version)
}

#[derive(Debug)]
pub struct Fetched {
    pub version: String,
    pub artifact: String,
    pub binary: Vec<u8>,
    pub signature: String,
}

pub fn fetch_release_for_install(source: &mut dyn Source, base: &str, version: &str, target: &str, exe: &std::path::Path, config: &crate::config::Config, data_root: &std::path::Path) -> Result<Fetched, String> {
    super::space::require_update_room(exe, LARGEST_RELEASE_BYTES as u64, super::space::floor_bytes(config), Some(data_root))
        .map_err(|mut said| { said.push_str(" The release download was not started."); said })?;
    super::apply::writable_in_place(exe)?;
    fetch_release(source, base, version, target)
}

pub fn fetch_release(source: &mut dyn Source, base: &str, version: &str, target: &str) -> Result<Fetched, String> {
    let artifact = artifact_for(version, target)
        .ok_or_else(|| format!("No release is published for this build's platform ({target}). The operator should build and install from source instead."))?;
    let url = download_url(base, version, &artifact);
    let binary = source.read_bytes(&url).map_err(|said| not_among_the_assets(said, &artifact, version))?;
    let signature = source.read_text(&format!("{url}.minisig")).map_err(|said| not_among_the_assets(said, &format!("{artifact}.minisig"), version))?;
    let published = source.read_text(&format!("{url}.sha256")).map_err(|said| not_among_the_assets(said, &format!("{artifact}.sha256"), version))?;
    let digest: String = sha2::Sha256::digest(&binary).iter().map(|byte| format!("{byte:02x}")).collect();
    let said = published.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
    if said != digest {
        return Err(format!("{artifact} does not match the checksum published beside it. Nothing was installed. The Resolute maintainer must repair the published release address or assets before the operator retries."));
    }
    Ok(Fetched { version: version.to_string(), artifact, binary, signature })
}

pub fn verify_release(fetched: &Fetched, key: &crate::security::signing::PublicKey) -> Result<String, String> {
    if *key == crate::security::signing::PublicKey::Absent {
        return Err("This build has no embedded signing key, so it cannot check that a download is a real release, and it does not install one it cannot check. The operator should install a signed release, which can update itself.".into());
    }
    let used = crate::security::signing::verified_key(key, &fetched.signature, &fetched.binary).map_err(|why| format!("The download of {} is not signed by the key this build trusts, or its signing key was revoked. {why} Nothing was installed. The operator must obtain a release signed by an unrevoked embedded key before retrying.", fetched.version))?;
            let signed_as = minisign_verify::Signature::decode(&fetched.signature)
                .map(|signature| signature.trusted_comment().trim().to_string())
                .unwrap_or_default();
            if signed_as != signed_comment(&fetched.artifact) {
                return Err(format!(
                    "The download offered as {} was signed as \"{}\": a real release published under \
                     another version's name. Nothing was installed. The Resolute maintainer must repair the published release address or assets before the operator retries.",
                    fetched.artifact,
                    as_printed(&signed_as)
                ));
            }
    Ok(used)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_low_disk_fetch_never_reads_the_binary_or_writes_a_probe() {
        struct Counted { bytes: usize }
        impl Source for Counted {
            fn read_text(&mut self, _: &str) -> Result<String, String> { panic!("a refused download read metadata"); }
            fn read_bytes(&mut self, _: &str) -> Result<Vec<u8>, String> { self.bytes += 1; Err("download reached".into()) }
        }
        let root = crate::storage::scratch::root().join(format!("download-space-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let exe = root.join("resolute");
        std::fs::write(&exe, b"installed bytes").unwrap();
        let config = crate::config::from_str_for_test("");
        let mut source = Counted { bytes: 0 };
        super::super::space::FREE_BYTES.with(|free| free.set(Some(0)));
        let result = fetch_release_for_install(&mut source, "https://example.test/releases", "1.2.3", "x86_64-unknown-linux-musl", &exe, &config, &root);
        super::super::space::FREE_BYTES.with(|free| free.set(None));
        let files = std::fs::read_dir(&root).unwrap().count();
        let bytes = std::fs::read(&exe).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(result.as_ref().is_err_and(|said| said.contains("free space") && said.contains("download was not started")), "{result:?}");
        assert_eq!(source.bytes, 0);
        assert_eq!(files, 1);
        assert_eq!(bytes, b"installed bytes");
    }

    struct AssetGone;

    impl super::Source for AssetGone {
        fn read_text(&mut self, url: &str) -> Result<String, String> {
            Err(format!("{url} answered 404."))
        }
        fn read_bytes(&mut self, url: &str) -> Result<Vec<u8>, String> {
            Err(format!("{url} answered 404."))
        }
    }

    #[test]
    fn a_404_on_latest_is_an_unpublished_release_and_a_404_on_an_asset_is_a_missing_asset() {
        let said = super::latest(&mut AssetGone, "https://example.test/releases").unwrap_err();
        assert!(said.contains("not published for anonymous download"), "{said}");
        let said = super::fetch_release(&mut AssetGone, "https://example.test/releases", "1.2.3", "x86_64-unknown-linux-musl").unwrap_err();
        assert!(said.contains("resolute-v1.2.3-x86_64-linux-musl is not among the assets of release v1.2.3"), "{said}");
        assert!(!said.contains("make the repository public"), "a missing asset was diagnosed as a private repository: {said}");
    }

    use super::*;

    #[test]
    fn only_an_https_location_is_a_release_location() {
        assert_eq!(location_from(Some("https://example.org/r/")), Some("https://example.org/r".into()));
        assert_eq!(location_from(Some("http://example.org/r")), None);
        assert_eq!(location_from(Some("https://")), None);
        assert_eq!(location_from(Some("  ")), None);
        assert_eq!(location_from(None), None);
    }

    #[test]
    fn the_artifact_name_matches_what_a_release_publishes() {
        assert_eq!(artifact_for("0.9.0", "x86_64-unknown-linux-musl").as_deref(), Some("resolute-v0.9.0-x86_64-linux-musl"));
        assert_eq!(artifact_for("v0.9.0", "aarch64-unknown-linux-gnu").as_deref(), Some("resolute-v0.9.0-aarch64-linux-gnu"));
        assert_eq!(artifact_for("0.9.0", "riscv64gc-unknown-linux-gnu"), None);
        assert_eq!(download_url("https://h", "0.9.0", "a"), "https://h/download/v0.9.0/a");
    }

    #[test]
    fn a_release_is_newer_than_its_candidates_and_candidates_count_up() {
        assert_eq!(is_newer("0.8.2", "0.8.2-RC1"), Some(true));
        assert_eq!(is_newer("0.8.2-RC2", "0.8.2-RC1"), Some(true));
        assert_eq!(is_newer("0.8.2-RC10", "0.8.2-RC9"), Some(true));
        assert_eq!(is_newer("0.8.2-RC1", "0.8.2"), Some(false));
        assert_eq!(is_newer("0.8.2", "0.8.2"), Some(false));
        assert_eq!(is_newer("0.8.1", "0.8.2-RC1"), Some(false));
        assert_eq!(is_newer("0.9.0-RC1", "0.8.2"), Some(true));
        assert_eq!(is_newer("v1.0.0", "0.8.2"), Some(true));
        assert_eq!(is_newer("0.9.0", "0.9.0+git-abc"), Some(false), "build metadata with a hyphen in it read as a prerelease, so the same release is offered again");
        assert_eq!(is_newer("0.9.1", "0.9.0+git-abc"), Some(true));
        assert_eq!(is_newer("nonsense", "0.8.2"), None);
    }
}

fn release_block_on<F: std::future::Future>(future: F) -> Result<F::Output, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|why| format!("The release HTTP runtime could not start: {why}. The operator should repair host resources and retry."))?;
    let answer = runtime.block_on(async {
        tokio::pin!(future);
        loop {
            if crate::sandbox::kill::this_thread_is_told_to_stop() { return Err("The release request was stopped before it finished. The operator can run `resolute update check` again.".into()); }
            if let Ok(answer) = tokio::time::timeout(std::time::Duration::from_millis(100), &mut future).await { return Ok(answer); }
        }
    });
    runtime.shutdown_background();
    answer
}

#[cfg(test)]
mod a_release_deadline_does_not_wait_for_background_resolution {
    #[test]
    fn a_finished_release_future_does_not_wait_for_a_blocking_runtime_worker() {
        let (finished, joined) = std::sync::mpsc::channel();
        let began = std::time::Instant::now();
        let result = super::release_block_on(async move {
            let (started, ready) = tokio::sync::oneshot::channel();
            tokio::task::spawn_blocking(move || {
                started.send(()).unwrap();
                std::thread::sleep(std::time::Duration::from_secs(1));
                finished.send(()).unwrap();
            });
            ready.await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        });
        let returned = began.elapsed();
        joined.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        assert!(result.is_ok(), "the release runtime did not answer: {result:?}");
        assert!(returned < std::time::Duration::from_millis(500), "runtime teardown extended the completed release deadline: {returned:?}");
    }
}
