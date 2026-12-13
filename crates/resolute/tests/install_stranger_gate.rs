mod common;

#[path = "common/release_host.rs"]
mod release_host;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::{FakeProvider, MODEL_ID, Reply};
use release_host::ReleaseHost;

const TEN_MINUTES: Duration = Duration::from_secs(600);

const TAG: &str = concat!("v", env!("CARGO_PKG_VERSION"));

fn require_tools() {
    for tool in ["sh", "bash", "minisign", "openssl", "python3", "curl", "sha256sum"] {
        assert!(
            which(tool).is_some(),
            "the install gate needs `{tool}` and it is not on PATH. \
             This gate drives the real install path; there is nothing to fake it with."
        );
    }
}

fn which(program: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")?
        .to_str()?
        .split(':')
        .map(|dir| Path::new(dir).join(program))
        .find(|path| path.is_file())
}

fn sandbox_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn run(command: &mut Command) -> (bool, String) {
    let out = command.output().expect("the command did not run");
    let mut all = String::from_utf8_lossy(&out.stdout).into_owned();
    all.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.success(), all)
}

struct Published {
    root: PathBuf,
    www: PathBuf,
    version: String,
}

struct Signer {
    key: PathBuf,
    binary: PathBuf,
}

impl Signer {
    fn once() -> &'static Signer {
        static SIGNER: std::sync::OnceLock<Signer> = std::sync::OnceLock::new();
        SIGNER.get_or_init(Signer::built)
    }

    fn built() -> Signer {
        let home = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("keyed-release");
        std::fs::create_dir_all(&home).unwrap();
        let key = home.join("test.key");
        let public = home.join("test.pub");
        if !key.is_file() || !public.is_file() {
            let _ = std::fs::remove_file(&key);
            let _ = std::fs::remove_file(&public);
            let (ok, out) = run(Command::new("minisign")
                .args(["-G", "-W", "-s"])
                .arg(&key)
                .arg("-p")
                .arg(&public));
            assert!(ok, "could not generate a signing key: {out}");
        }
        let embedded = std::fs::read_to_string(&public)
            .unwrap()
            .lines()
            .nth(1)
            .expect("a minisign public key file has the key on its second line")
            .trim()
            .to_string();
        let target = home.join("target");
        let (ok, out) = run(Command::new(env!("CARGO"))
            .args(["build", "--locked", "--bin", "resolute"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .env("CARGO_TARGET_DIR", &target)
            .env("RESOLUTE_MINISIGN_PUBKEY", &embedded)
            .env("RESOLUTE_RELEASE_BASE_URL", "https://release.example.com"));
        assert!(ok, "the release binary could not be built with the signing key embedded: {out}");
        let binary = target.join("debug/resolute");
        assert!(
            std::fs::read(&binary).unwrap().windows(embedded.len()).any(|w| w == embedded.as_bytes()),
            "the binary built for the release does not carry the key it was built with"
        );
        Signer { key, binary }
    }
}

impl Published {
    fn publish(tag: &str) -> Published {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-stranger-release-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let dist = root.join("dist");
        std::fs::create_dir_all(root.join("install")).unwrap();
        std::fs::create_dir_all(root.join("ops")).unwrap();
        std::fs::create_dir_all(&dist).unwrap();

        let repo = sandbox_root();
        std::fs::copy(
            repo.join("install/install.sh"),
            root.join("install/install.sh"),
        )
        .unwrap();
        std::fs::copy(
            repo.join("ops/sign-release.sh"),
            root.join("ops/sign-release.sh"),
        )
        .unwrap();
        let version = tag.trim_start_matches('v').to_string();
        std::fs::write(root.join("VERSION"), format!("{version}\n")).unwrap();

        let signer = Signer::once();
        let artifact = format!("resolute-{tag}-{}-linux-musl", std::env::consts::ARCH);
        std::fs::copy(&signer.binary, dist.join(&artifact)).unwrap();
        let (ok, out) = run(Command::new("sh")
            .arg("-c")
            .arg(format!("sha256sum '{artifact}' > '{artifact}.sha256'"))
            .current_dir(&dist));
        assert!(ok, "the build's checksum could not be written: {out}");

        let (ok, out) = run(Command::new("sh")
            .arg(root.join("ops/sign-release.sh"))
            .env("RESOLUTE_SECRET_KEY", &signer.key)
            .env("RESOLUTE_RELEASE_BASE_URL", "https://release.example.com"));
        assert!(ok, "the release did not sign: {out}");
        assert!(
            out.contains("install.sh  rendered with the public key embedded"),
            "the published installer must carry the key, or it fails closed: {out}"
        );

        let published_installer = std::fs::read_to_string(root.join("dist/install.sh")).unwrap();
        assert!(
            published_installer
                .contains("BASE_URL=\"${RESOLUTE_BASE_URL:-https://release.example.com}\""),
            "the published installer did not get the release location embedded"
        );
        assert!(
            !published_installer
                .contains("BASE_URL=\"${RESOLUTE_BASE_URL:-__FL_RELEASE_BASE_URL__}\""),
            "the release location placeholder survived into the published installer"
        );
        assert_eq!(
            std::fs::read_to_string(dist.join("latest.txt"))
                .expect("sign-release.sh must write latest.txt")
                .trim(),
            version,
            "latest.txt must name the version that was just built"
        );

        let www = dist.join("publish").join(tag);
        assert!(
            out.contains(&format!(
                "create the GitHub release for tag {tag} at https://release.example.com and upload every file in {} as its assets",
                www.display()
            )),
            "sign-release.sh does not name the release to create and the folder whose files are its assets, so a release is put up in a shape the installer cannot read: {out}"
        );
        assert_eq!(
            std::fs::read_to_string(www.join("latest.txt"))
                .expect("the release's assets carry latest.txt")
                .trim(),
            version,
            "the latest.txt among the release's assets does not name the version just built"
        );
        assert_eq!(
            std::fs::read_to_string(www.join("install.sh")).expect("the release's assets carry the installer"),
            published_installer,
            "the installer among the release's assets is not the rendered one"
        );

        Published { root, www, version }
    }

    fn serve(&self) -> ReleaseHost {
        let host = ReleaseHost::serve(&self.root.join("github"));
        host.attach(&self.www);
        host.latest_is(&self.version);
        host
    }

    fn artifact(&self, tag: &str) -> PathBuf {
        let target = resolute::install::requirements::Arch::current()
            .release_target()
            .expect("this machine has no release artifact");
        self.www.join(format!("resolute-{tag}-{target}"))
    }
}

impl Drop for Published {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn gate_a_port_answering_is_not_proof_that_this_server_took_it() {
    let held = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a port to hold");
    let port = held
        .local_addr()
        .expect("a bound listener with an address")
        .port();
    let root = resolute::storage::scratch::root().join(format!(
        "resolute-release-serving-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&root).unwrap();
    let ready = root.join("serve.ready");

    assert!(
        !serving(&ready, port),
        "a port this test alone is listening on was taken as proof that a server \
         nobody started had bound it"
    );
    std::fs::write(&ready, "").unwrap();
    assert!(
        serving(&ready, port),
        "a marker and an answer together are not taken as proof"
    );
    assert!(
        !serving(&ready, 0),
        "a marker alone was taken as proof, on a port nothing can be listening on"
    );
    let _ = std::fs::remove_dir_all(&root);
    drop(held);
}

fn serving(ready: &std::path::Path, port: u16) -> bool {
    ready.exists() && std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
}

struct Stranger {
    root: PathBuf,
}

impl Stranger {
    fn new(tag: &str) -> Stranger {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-stranger-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
        Stranger { root }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    fn bin_dir(&self) -> PathBuf {
        self.home().join(".local/bin")
    }

    fn installed(&self) -> PathBuf {
        self.bin_dir().join("resolute")
    }

    fn data_root(&self) -> PathBuf {
        self.home().join(".resolute")
    }

    fn cli(&self, args: &[&str], stdin: &str) -> (bool, String) {
        use std::io::Write as _;
        let mut child = Command::new(self.installed())
            .args(args)
            .current_dir(self.project())
            .env("HOME", self.home())
            .env("RESOLUTE_HOME", self.data_root())
            .env("NO_COLOR", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the installed binary did not run");
        if let Some(mut pipe) = child.stdin.take() {
            let _ = pipe.write_all(stdin.as_bytes());
        }
        let out = child.wait_with_output().expect("it did not finish");
        let mut all = String::from_utf8_lossy(&out.stdout).into_owned();
        all.push_str(&String::from_utf8_lossy(&out.stderr));
        (out.status.success(), strip_ansi(&all))
    }
}

impl Drop for Stranger {
    fn drop(&mut self) {
        common::processes::stop_daemon(&self.data_root());
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            out.push(ch);
            continue;
        }
        for next in chars.by_ref() {
            if next.is_ascii_alphabetic() {
                break;
            }
        }
    }
    out
}

const ONE_COMMAND: &str = "curl -fsSL --proto '=https' --proto-redir '=https' --tlsv1.2 \"$RESOLUTE_BASE_URL/latest/download/install.sh\" | sh";

fn install(stranger: &Stranger, host: &ReleaseHost) -> (bool, String) {
    let mut command = Command::new("bash");
    command
        .args(["-c", &format!("set -o pipefail; {ONE_COMMAND}")])
        .current_dir(stranger.project())
        .env("HOME", stranger.home())
        .env("RESOLUTE_HOME", stranger.data_root())
        .env("RESOLUTE_INSTALL_DIR", stranger.bin_dir())
        .env("RESOLUTE_BASE_URL", host.base_url())
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .stdin(Stdio::null());
    host.trusted_by(&mut command);
    run(&mut command)
}

#[test]
fn the_install_guide_gives_the_one_command_this_gate_installs_with() {
    let guide = std::fs::read_to_string(sandbox_root().join("docs/install.md")).expect("install.md reads");
    let typed = ONE_COMMAND.replace("\"$RESOLUTE_BASE_URL", "https://github.com/Freedom-LLM/Resolute/releases").replace("install.sh\"", "install.sh");
    assert!(
        guide.contains(&typed),
        "install.md does not give `{typed}`, the one command this gate installs a stranger with, so the gate walks a path the guide does not"
    );
}

fn one_command_against(host: &ReleaseHost, stranger: &Stranger) -> (bool, String) {
    let mut command = Command::new("bash");
    command
        .args(["-c", ONE_COMMAND])
        .current_dir(stranger.project())
        .env("HOME", stranger.home())
        .env("RESOLUTE_HOME", stranger.data_root())
        .env("RESOLUTE_INSTALL_DIR", stranger.bin_dir())
        .env("RESOLUTE_BASE_URL", host.base_url())
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .stdin(Stdio::null());
    host.trusted_by(&mut command);
    run(&mut command)
}

#[test]
fn what_the_install_guide_says_a_bare_curl_failure_means_is_what_curl_prints() {
    let guide = std::fs::read_to_string(sandbox_root().join("docs/install.md")).expect("install.md reads");
    let method = guide
        .split("## 1. One command")
        .nth(1)
        .and_then(|after| after.split("\n## ").next())
        .expect("install.md has method 1");
    let download_first = ONE_COMMAND
        .replace("\"$RESOLUTE_BASE_URL", "-o install.sh https://github.com/Freedom-LLM/Resolute/releases")
        .replace("install.sh\" | sh", "install.sh");
    for needed in [download_first.as_str(), "sh install.sh", "curl: (22) The requested URL returned error: 404", "curl: (1) Protocol \"http\""] {
        assert!(
            method.contains(needed),
            "install.md method 1 does not carry `{needed}`, so a stranger whose one command printed only a curl line is not told what it means or how to see the installer's own sentences"
        );
    }

    let work = resolute::storage::scratch::root().join(format!("resolute-bare-curl-{}", std::process::id()));
    let host = ReleaseHost::serve(&work);
    host.latest_is("0.0.0-never-published");
    let stranger = Stranger::new("bare-curl");
    let (_, said) = one_command_against(&host, &stranger);
    assert!(
        said.contains("curl: (22) The requested URL returned error: 404") && !said.contains("Resolute installer"),
        "with no release published, the one command does not print the 404 line install.md quotes: {said}"
    );
    let empty = work.join("v0.0.1");
    std::fs::create_dir_all(&empty).expect("a release folder");
    std::fs::write(empty.join("install.sh"), "echo 'Resolute installer'\n").expect("an asset");
    host.attach(&empty);
    host.latest_is("0.0.1");
    host.redirects_off_https(true);
    let (_, said) = one_command_against(&host, &stranger);
    assert!(
        said.contains("curl: (1) Protocol \"http\"") && (said.contains("disabled") || said.contains("not supported")) && !said.contains("Resolute installer"),
        "a release location redirecting off HTTPS does not make the one command print the line install.md quotes: {said}"
    );
    assert!(!host.served_plain(), "curl fetched the installer over plain http: {:#?}", host.requests());
    assert!(!stranger.installed().exists(), "a bare curl failure installed something");
}

#[test]
fn a_stranger_installs_configures_and_runs_a_task_in_under_ten_minutes() {
    require_tools();
    Signer::once();
    let started = Instant::now();

    let provider = FakeProvider::start(vec![Reply::text(
        "Done — the file says the project is called Resolute.",
    )]);

    let published = Published::publish(TAG);
    let host = published.serve();
    let stranger = Stranger::new("gate");

    assert!(
        !stranger.installed().exists() && !stranger.data_root().exists(),
        "the fixture is not a fresh account"
    );

    let (ok, out) = install(&stranger, &host);
    assert!(ok, "the install did not complete:\n{out}");
    for asked in [
        "/releases/latest/download/install.sh".to_string(),
        "/releases/latest/download/latest.txt".to_string(),
        format!("/releases/download/{TAG}/{}", published.artifact(TAG).file_name().unwrap().to_string_lossy()),
    ] {
        assert!(
            host.asked_for(&asked),
            "the stranger's install never asked the release location for {asked}, so it did not walk GitHub's addresses: {:#?}",
            host.requests()
        );
    }
    assert!(
        host.requests().iter().any(|line| line.starts_with("objects 200 ")),
        "no byte came from the host GitHub redirects downloads to, so no redirect was followed: {:#?}",
        host.requests()
    );
    assert!(
        out.contains("Verifying signature"),
        "the installer must verify before it installs:\n{out}"
    );
    assert!(
        stranger.installed().is_file(),
        "nothing was installed at {}:\n{out}",
        stranger.installed().display()
    );

    let (ok, version) = stranger.cli(&["version"], "");
    assert!(
        ok,
        "the installed binary cannot report its version: {version}"
    );
    assert!(
        version.contains(env!("CARGO_PKG_VERSION")),
        "the installed binary is not this build: {version}"
    );

    let answers = format!("2\n3\n{}\n1\ny\n", provider.base_url());
    let (_, setup) = stranger.cli(&["setup", "--answers-on-stdin", "model"], &answers);
    assert!(
        setup.contains(MODEL_ID),
        "the wizard did not list the model the provider serves:\n{setup}"
    );
    assert!(
        setup.contains("The model answered from this shell"),
        "the wizard's test message must reach the model and report success:\n{setup}"
    );
    assert!(
        !setup.contains("not built yet"),
        "the wizard told the operator a shipped subsystem does not exist:\n{setup}"
    );

    let config = std::fs::read_to_string(stranger.data_root().join("config.toml"))
        .expect("the wizard wrote no config");
    assert!(
        config.contains(MODEL_ID) && config.contains(&provider.base_url()),
        "the configured model did not reach the config:\n{config}"
    );

    let (_, session) = stranger.cli(&["run", "what is this project called?"], "");
    assert!(
        session.contains("the project is called Resolute"),
        "the model's answer never reached the operator:\n{session}"
    );
    assert!(
        !session.to_lowercase().contains("error:"),
        "the session reported an error:\n{session}"
    );
    assert!(
        !provider.requests().is_empty(),
        "no request reached the provider, so nothing was actually run"
    );

    let (ok, verified) = stranger.cli(&["version", "--verify"], "");
    assert!(
        ok && verified.contains("Signature verified."),
        "the installed release cannot verify its own signature: {verified}"
    );

    let (ok, sessions) = stranger.cli(&["sessions"], "");
    assert!(ok, "sessions did not list: {sessions}");

    let (_, doctor) = stranger.cli(&["doctor"], "");
    let short_of_disk = doctor
        .split("GB free at")
        .next()
        .and_then(|before| before.rsplit(char::is_whitespace).next())
        .and_then(|gb| gb.parse::<f64>().ok())
        .is_some_and(|gb| gb < 20.0);
    for line in doctor.lines() {
        if line.starts_with("RED") {
            assert!(
                line.contains("Connected servers")
                    || (line.contains("Disk space") && short_of_disk),
                "a fresh, correct install must not report this red:\n{line}\n\nfull report:\n{doctor}"
            );
        }
    }
    assert!(
        doctor.contains("Model configured") && !doctor.contains("RED     Model configured"),
        "the model was configured and doctor disagrees:\n{doctor}"
    );

    let elapsed = started.elapsed();
    assert!(
        elapsed < TEN_MINUTES,
        "ten minutes are allowed; this walk took {elapsed:?}"
    );
}

#[test]
fn an_installer_offered_a_tampered_binary_refuses_and_installs_nothing() {
    require_tools();

    let published = Published::publish("v0.0.0-tampered");
    let artifact = published.artifact("v0.0.0-tampered");

    let mut bytes = std::fs::read(&artifact).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0xff;
    std::fs::write(&artifact, &bytes).unwrap();

    let host = published.serve();
    let stranger = Stranger::new("control");

    let mut command = Command::new("bash");
    command
        .args(["-c", &format!("set -o pipefail; {ONE_COMMAND}")])
        .current_dir(stranger.project())
        .env("HOME", stranger.home())
        .env("RESOLUTE_HOME", stranger.data_root())
        .env("RESOLUTE_INSTALL_DIR", stranger.bin_dir())
        .env("RESOLUTE_BASE_URL", host.base_url())
        .env("RESOLUTE_VERSION", "v0.0.0-tampered")
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .stdin(Stdio::null());
    host.trusted_by(&mut command);
    let (ok, out) = run(&mut command);

    assert!(!ok, "the installer accepted a tampered binary:\n{out}");
    assert!(
        out.contains("Signature or checksum verification failed"),
        "the refusal must say what failed:\n{out}"
    );
    assert!(
        !stranger.installed().exists(),
        "a refused install left a binary at {}",
        stranger.installed().display()
    );
}

#[test]
fn a_release_location_that_redirects_off_https_installs_nothing() {
    require_tools();
    let published = Published::publish(TAG);
    let host = published.serve();
    let stranger = Stranger::new("plain");

    host.redirects_off_https(true);
    let mut command = Command::new("sh");
    command
        .arg(published.www.join("install.sh"))
        .current_dir(stranger.project())
        .env("HOME", stranger.home())
        .env("RESOLUTE_HOME", stranger.data_root())
        .env("RESOLUTE_INSTALL_DIR", stranger.bin_dir())
        .env("RESOLUTE_BASE_URL", host.base_url())
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .stdin(Stdio::null());
    host.trusted_by(&mut command);
    let (ok, out) = run(&mut command);

    assert!(!ok, "the installer followed a redirect off HTTPS and finished:\n{out}");
    let refused = format!("{}/objects/{TAG}/latest.txt", host.plain_origin());
    assert!(
        out.contains(&format!("was redirected to {refused}, which is not HTTPS")) && out.contains("nothing was downloaded from it"),
        "the refusal does not name the address it would not follow:\n{out}"
    );
    assert!(!host.served_plain(), "a byte was fetched over plain http: {:#?}", host.requests());
    assert!(
        !stranger.installed().exists(),
        "a refused install left a binary at {}",
        stranger.installed().display()
    );
}
