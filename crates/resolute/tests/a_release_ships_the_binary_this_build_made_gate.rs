#[path = "common/reads.rs"]
mod reads;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn write(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
    std::fs::write(path, body).expect("a file");
}

fn executable(path: &Path, body: &str) {
    write(path, body);
    let mut mode = std::fs::metadata(path).expect("metadata").permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut mode, 0o755);
    std::fs::set_permissions(path, mode).expect("executable");
}

const SIGNING_KEY: &str = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";

struct Build {
    root: PathBuf,
    version: String,
    key: Option<&'static str>,
    location: Option<&'static str>,
}

const LOCATION: &str = "https://release.example.com";

fn cargo_that_embeds(root: &Path, version: &str, key: &str) -> String {
    let fresh = root.join("elsewhere/x86_64-unknown-linux-musl/release/resolute");
    format!(
        "#!/bin/sh\nmkdir -p '{dir}'\ncat > '{fresh}' <<EOF\n#!/bin/sh\nKEY={key}\nLOCATION=$RESOLUTE_RELEASE_BASE_URL\n[ \"\\$1\" = version ] && {{ echo 'No signature file found alongside this artifact.'; exit 1; }}\necho \"resolute {version}\"\necho fresh >/dev/null\nEOF\nchmod 755 '{fresh}'\nprintf '%s\\n' '{{\"reason\":\"compiler-artifact\",\"executable\":\"{fresh}\"}}'\n",
        dir = fresh.parent().expect("a parent").display(),
        fresh = fresh.display(),
    )
}

impl Build {
    fn staged() -> Self {
        let root = resolute::storage::scratch::root().join(format!(
            "release-build-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        let krate = root.join("repo/crates/resolute");
        for script in ["ops/build-release.sh", "packaging/artifact.sh", "packaging/readback.sh", "packaging/toolchain.sh", "VERSION", "Dockerfile"] {
            write(&krate.join(script), &reads::must_read(&crate_root().join(script)));
        }
        executable(&krate.join("ops/build-dashboard.sh"), "#!/bin/sh\necho dashboard\n");
        let version = reads::must_read(&krate.join("VERSION")).trim().to_string();
        let pinned = reads::must_read(&krate.join("Dockerfile"))
            .lines()
            .find_map(|line| line.strip_prefix("FROM rust:").map(|rest| rest.split(|c: char| !(c.is_ascii_digit() || c == '.')).next().unwrap_or("").to_string()))
            .expect("the Dockerfile pins a Rust");
        let tools = root.join("tools");
        executable(&tools.join("rustc"), &format!("#!/bin/sh\necho 'rustc {pinned}.0 (pinned)'\n"));
        executable(&tools.join("rustup"), "#!/bin/sh\necho x86_64-unknown-linux-musl\n");
        executable(
            &tools.join("git"),
            "#!/bin/sh\nwhile [ $# -gt 0 ]; do if [ \"$1\" = -o ]; then echo source > \"$2\"; fi; shift; done\nexit 0\n",
        );
        executable(&tools.join("file"), "#!/bin/sh\necho 'ELF 64-bit LSB pie executable, static-pie linked'\n");
        executable(
            &tools.join("strings"),
            "#!/bin/sh\ni=0\nwhile [ $i -lt 1200 ]; do echo \"resolute line $i\"; i=$((i + 1)); done\n",
        );
        executable(&tools.join("cargo"), &cargo_that_embeds(&root, &version, "$RESOLUTE_MINISIGN_PUBKEY"));
        executable(
            &root.join("repo/target/x86_64-unknown-linux-musl/release/resolute"),
            &format!("#!/bin/sh\necho \"resolute {version}\"\necho stale >/dev/null\n"),
        );
        Self { root, version, key: Some(SIGNING_KEY), location: Some(LOCATION) }
    }

    fn built_without_the_key(self) -> Self {
        executable(&self.root.join("tools/cargo"), &cargo_that_embeds(&self.root, &self.version, ""));
        self
    }

    fn dist(&self) -> PathBuf {
        self.root.join("repo/crates/resolute/dist")
    }

    fn run(&self) -> (bool, String) {
        let path = format!("{}:{}", self.root.join("tools").display(), std::env::var("PATH").unwrap_or_default());
        let mut command = Command::new("sh");
        command.env_remove("RESOLUTE_MINISIGN_PUBKEY").env_remove("RESOLUTE_RELEASE_BASE_URL");
        if let Some(key) = self.key {
            command.env("RESOLUTE_MINISIGN_PUBKEY", key);
        }
        if let Some(location) = self.location {
            command.env("RESOLUTE_RELEASE_BASE_URL", location);
        }
        let output = command
            .arg(self.root.join("repo/crates/resolute/ops/build-release.sh"))
            .env("PATH", path)
            .env("CARGO_TARGET_DIR", self.root.join("elsewhere"))
            .stdin(Stdio::null())
            .output()
            .expect("the release build starts");
        let body = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        println!("exit: {:?}\n{body}", output.status.code());
        (output.status.success(), body)
    }
}

impl Drop for Build {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn a_release_ships_the_binary_cargo_built_and_not_one_left_in_target() {
    let build = Build::staged();
    let (ok, out) = build.run();
    assert!(ok, "the control failed: the staged release build did not finish:\n{out}");
    let shipped = build.dist().join(format!("resolute-v{}-x86_64-linux-musl", build.version));
    let body = reads::must_read(&shipped);
    assert!(
        body.contains("fresh"),
        "the release shipped the binary left in target/ by an earlier build, not the one this build made where CARGO_TARGET_DIR points:\n{body}"
    );
    let checked = Command::new("sha256sum")
        .args(["-c", "--status"])
        .arg(format!("{}.sha256", shipped.file_name().expect("a name").to_string_lossy()))
        .current_dir(build.dist())
        .status()
        .expect("sha256sum runs");
    assert!(checked.success(), "the control failed: the shipped binary does not match the checksum written beside it");
}

#[test]
fn a_target_this_build_skipped_leaves_no_earlier_artifact_to_sign() {
    let build = Build::staged();
    let stale = build.dist().join(format!("resolute-v{}-aarch64-linux-musl", build.version));
    write(&stale, "an earlier build of this version\n");
    write(&PathBuf::from(format!("{}.sha256", stale.display())), "0  stale\n");
    let (ok, out) = build.run();
    assert!(ok, "the control failed: the staged release build did not finish:\n{out}");
    assert!(out.contains("NOT BUILT"), "the control failed: the build did not say aarch64 was not built:\n{out}");
    assert!(
        !stale.exists(),
        "the build said aarch64 was not built and left an earlier aarch64 artifact in dist, which the signer signs and the release publishes"
    );
}

#[test]
fn a_release_is_not_built_without_the_key_that_will_sign_it() {
    let mut build = Build::staged();
    build.key = None;
    let (ok, out) = build.run();
    assert!(!ok, "a release was built with no signing key to embed, so it could not verify itself once installed:\n{out}");
    assert!(out.contains("RESOLUTE_MINISIGN_PUBKEY"), "the refusal does not say what to set:\n{out}");
    assert!(
        !build.dist().join(format!("resolute-v{}-x86_64-linux-musl", build.version)).exists(),
        "a refused build left an artifact in dist for the signer to find"
    );
}

#[test]
fn a_release_is_built_for_the_github_release_location_unless_told_another_https_one() {
    let mut build = Build::staged();
    build.location = None;
    let (ok, out) = build.run();
    assert!(ok, "a release with no override was refused instead of built for the release location:\n{out}");
    let shipped = build.dist().join(format!("resolute-v{}-x86_64-linux-musl", build.version));
    assert!(
        reads::must_read(&shipped).contains("LOCATION=https://github.com/Freedom-LLM/Resolute/releases\n"),
        "a release built with no override does not ask https://github.com/Freedom-LLM/Resolute/releases for its updates:\n{}",
        reads::must_read(&shipped)
    );
    let mut build = Build::staged();
    build.location = Some("http://release.example.com");
    let (ok, out) = build.run();
    assert!(!ok && out.contains("https://"), "a release was built to fetch its updates over plain http:\n{out}");
    assert!(out.contains("RESOLUTE_RELEASE_BASE_URL") && out.contains("http://release.example.com"), "the refusal does not name the override it refused:\n{out}");
    assert!(
        !build.dist().join(format!("resolute-v{}-x86_64-linux-musl", build.version)).exists(),
        "a refused build left an artifact in dist for the signer to find"
    );
}

#[test]
fn a_binary_that_does_not_carry_the_key_it_was_built_with_is_not_shipped() {
    let build = Build::staged().built_without_the_key();
    let (ok, out) = build.run();
    assert!(!ok, "the build shipped a binary that does not carry its signing key:\n{out}");
    assert!(out.contains("does not carry the signing key"), "{out}");
    assert!(
        !build.dist().join(format!("resolute-v{}-x86_64-linux-musl", build.version)).exists(),
        "a binary without its key was copied into dist"
    );
}
