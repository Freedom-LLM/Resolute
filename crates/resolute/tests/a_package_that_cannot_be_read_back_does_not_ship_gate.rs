mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn packaging(script: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("packaging")
        .join(script)
}

fn on_this_host(tool: &str) {
    let found = Command::new("sh")
        .args(["-c", &format!("command -v {tool}")])
        .stdout(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    assert!(
        found,
        "{tool} is not on this host, so this gate cannot build the package it \
         checks and must not say the check holds"
    );
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let root = resolute::storage::scratch::root().join(format!(
            "readback-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).expect("a fixture root");
        Self(root)
    }

    fn deb(&self, name: &str, description: &str) -> PathBuf {
        on_this_host("dpkg-deb");
        let tree = self.0.join(format!("{name}-tree"));
        std::fs::create_dir_all(tree.join("DEBIAN")).expect("a control directory");
        std::fs::create_dir_all(tree.join("usr/bin")).expect("a payload directory");
        std::fs::write(tree.join("usr/bin/resolute"), "#!/bin/sh\nexit 0\n").expect("a payload");
        std::fs::write(
            tree.join("DEBIAN/control"),
            format!(
                "Package: resolute\nVersion: 0.0.1\nArchitecture: all\n\
                 Maintainer: Freedom LLM <security@freedomllm.ai>\n\
                 Description: {description}\n"
            ),
        )
        .expect("a control file");
        let out = self.0.join(format!("{name}.deb"));
        let built = Command::new("dpkg-deb")
            .args(["--build"])
            .arg(&tree)
            .arg(&out)
            .stdin(Stdio::null())
            .output()
            .expect("dpkg-deb runs");
        assert!(
            built.status.success() && out.is_file(),
            "the fixture package was not built: {}",
            String::from_utf8_lossy(&built.stderr)
        );
        out
    }

    fn bytes(&self, name: &str, body: &str) -> PathBuf {
        let out = self.0.join(name);
        std::fs::write(&out, body).expect("a file");
        out
    }

    fn check(&self, artifact: &Path, proof: &str, reader: &str) -> (i32, String) {
        let driver = self.0.join(format!("drive-{}.sh", NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::write(
            &driver,
            format!(
                ". '{}'\nassert_no_build_host \"$1\" '{proof}' {reader} \"$1\"\nprintf 'held %s\\n' \"$1\"\n",
                packaging("readback.sh").display()
            ),
        )
        .expect("a driver");
        let output = Command::new("timeout")
            .args(["--kill-after=3", "20", "sh"])
            .arg(&driver)
            .arg(artifact)
            .current_dir(&self.0)
            .stdin(Stdio::null())
            .output()
            .expect("sh runs");
        let body = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let code = output.status.code().unwrap_or(-1);
        println!("$ sh {} {}\nexit: {code}\n{body}", driver.display(), artifact.display());
        (code, body)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn home() -> String {
    let home = std::env::var("HOME").expect("a home to plant");
    assert!(
        home.len() > 2 && home.starts_with('/'),
        "the home this test plants, {home:?}, is not a path the check could find"
    );
    home
}

#[test]
fn control_a_clean_package_is_read_and_kept() {
    let fixture = Fixture::new();
    let deb = fixture.deb("clean", "an ordinary package");
    let (code, said) = fixture.check(&deb, "Package: resolute", "dpkg-deb -I");
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("held "), "{said}");
    assert!(deb.is_file(), "a clean package was deleted");
}

#[test]
fn a_package_naming_the_build_home_is_refused_and_deleted() {
    let fixture = Fixture::new();
    let deb = fixture.deb("planted", &format!("built under {}/work", home()));
    let stale = fixture.bytes("planted.deb.sha256", "0000 planted.deb\n");
    let (code, said) = fixture.check(&deb, "Package: resolute", "dpkg-deb -I");
    assert_ne!(code, 0, "{said}");
    assert!(
        said.contains("names the machine it was built on") && said.contains(&home()),
        "{said}"
    );
    assert!(!deb.exists(), "a package naming the build host was left for the signer");
    assert!(
        !stale.exists(),
        "the checksum of an earlier build was left beside the refusal for the signer to find"
    );
}

#[test]
fn a_package_that_cannot_be_read_back_is_a_refusal_not_a_pass() {
    let fixture = Fixture::new();
    let not_a_deb = fixture.bytes("broken.deb", "these bytes are not a package\n");
    let (code, said) = fixture.check(&not_a_deb, "Package: resolute", "dpkg-deb -I");
    assert_ne!(
        code, 0,
        "a package dpkg-deb could not open was passed as clean: {said}"
    );
    assert!(said.contains("could not be read back"), "{said}");
    assert!(
        !said.contains("names the machine it was built on"),
        "the refusal blames the package for what the reader failed to do: {said}"
    );
    assert!(!not_a_deb.exists(), "an unreadable package was left for the signer");
}

#[test]
fn a_read_that_did_not_produce_this_package_is_a_refusal() {
    let fixture = Fixture::new();
    let deb = fixture.deb("other", "an ordinary package");
    let (code, said) = fixture.check(&deb, "Package: something-else", "dpkg-deb -I");
    assert_ne!(code, 0, "{said}");
    assert!(said.contains("read back without"), "{said}");
    assert!(!deb.exists());
}

#[test]
fn an_rpm_that_cannot_be_read_back_is_a_refusal_not_a_pass() {
    on_this_host("rpm");
    let fixture = Fixture::new();
    let not_an_rpm = fixture.bytes("broken.rpm", "\n");
    let (code, said) = fixture.check(&not_an_rpm, "Name        : resolute", "rpm -qip");
    assert_ne!(code, 0, "{said}");
    assert!(said.contains("could not be read back") || said.contains("read back without"), "{said}");
    assert!(!not_an_rpm.exists());
}

#[test]
fn every_call_site_hands_the_check_a_reader_not_a_reading() {
    let mut seen = 0;
    for script in ["build-deb.sh", "build-rpm.sh"] {
        let text = common::reads::must_read(&packaging(script));
        for (at, line) in text.lines().enumerate() {
            if !line.trim_start().starts_with("assert_no_build_host") {
                continue;
            }
            seen += 1;
            assert!(
                !line.contains("$("),
                "{script}:{} hands the check text it already read, so a read that \
                 failed is indistinguishable from a package that is clean: {line}",
                at + 1
            );
        }
    }
    assert!(
        seen >= 2,
        "the walk found {seen} call sites, so finding nothing wrong proves nothing"
    );
}

#[test]
fn the_release_build_reads_back_what_it_writes_and_runs_what_it_built() {
    let text = common::reads::must_read(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("ops").join("build-release.sh"),
    );
    assert!(
        text.contains(". \"$CRATE/packaging/readback.sh\"") && text.contains("write_checksum \"$DIST/$name\""),
        "build-release.sh writes a checksum it never reads back"
    );
    let paths = text
        .split("assert_no_build_paths()")
        .nth(1)
        .expect("the build-path check is there");
    let body: String = paths.chars().take(1200).collect();
    assert!(
        body.contains("command -v strings") && body.contains("die \"strings is not on this host"),
        "a host without strings reads zero build paths and publishes:\n{body}"
    );
    assert!(
        body.contains("-ge 1000") && body.contains("grep -qF resolute"),
        "the build-path check does not prove strings read this binary before trusting an empty answer:\n{body}"
    );
    let runs = text
        .split("assert_runs_here()")
        .nth(1)
        .expect("the run check is there");
    let body: String = runs.chars().take(900).collect();
    assert!(
        body.contains("--version") && body.contains("does not run on it"),
        "the release build never starts the binary it built:\n{body}"
    );
    assert!(
        text.contains("assert_runs_here \"$built\" \"$target\""),
        "the run check exists and is never called"
    );
}
