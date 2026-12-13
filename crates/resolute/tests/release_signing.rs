use std::path::PathBuf;
use std::process::Command;

fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn repo_root() -> PathBuf {
    crate_root()
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .expect("the workspace root is an ancestor of the crate and holds .git")
        .to_path_buf()
}

fn read(relative: &str) -> String {
    let path = crate_root().join(relative);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("{} should be readable: {err}", path.display()))
}

#[test]
fn the_signing_script_exists_and_is_posix_sh() {
    let path = crate_root().join("ops/sign-release.sh");
    assert!(path.exists(), "a release requires a signing step");
    assert!(read("ops/sign-release.sh").starts_with("#!/bin/sh"));

    let checked = Command::new("sh").arg("-n").arg(&path).output().unwrap();
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
}

#[test]
fn minisign_is_the_whole_mechanism() {
    let script = read("ops/sign-release.sh");
    assert!(script.contains("minisign"));
    for absent in ["cosign", "sigstore", "gpg --sign"] {
        assert!(
            !script.contains(absent),
            "{absent} is not part of the signing mechanism"
        );
    }
}

#[test]
fn every_artifact_gets_both_a_signature_and_a_checksum() {
    let script = read("ops/sign-release.sh");
    let lines: Vec<&str> = script.lines().map(str::trim).collect();
    assert!(
        lines
            .iter()
            .any(|line| line.contains("sha256sum \"$name\" > \"$name.sha256\"")),
        "no artifact is checksummed"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("minisign -S -s \"$SECRET_KEY\" -m \"$artifact\"")),
        "no artifact is signed"
    );
}

#[test]
fn the_scripts_selection_signs_every_required_kind() {
    let script = read("ops/sign-release.sh");
    let skip = script
        .lines()
        .find(|line| line.contains(") continue ;;"))
        .expect("the signing loop must have a skip clause")
        .trim()
        .to_string();

    for kind in resolute::security::signing::ARTIFACT_KINDS {
        let artifact = format!("resolute-0.0.0-x86_64{kind}");
        assert!(
            resolute::security::signing::requires_signature(&artifact),
            "`{artifact}` is a signed artifact kind and `requires_signature` says no"
        );
        assert!(
            !skip.contains(&format!("*{kind}")),
            "a signature is required for `{kind}` and the script skips it: {skip}"
        );
    }

    for already in [".minisig", ".sha256"] {
        assert!(
            !resolute::security::signing::requires_signature(&format!("resolute{already}")),
            "`{already}` must not require a signature of its own"
        );
        assert!(
            skip.contains(&format!("*{already}")),
            "the script does not skip `{already}`: {skip}"
        );
    }

    assert!(
        script.contains(resolute::security::signing::SIGNATURE_SUFFIX),
        "the script writes a different suffix from the one the product looks for"
    );
}

#[test]
fn the_rotation_overlap_is_six_months() {
    assert_eq!(resolute::security::signing::ROTATION_OVERLAP_MONTHS, 6);
}

#[test]
fn the_signing_script_verifies_what_it_just_wrote() {
    let script = read("ops/sign-release.sh");
    let lines: Vec<&str> = script.lines().map(str::trim).collect();
    let signs = lines
        .iter()
        .position(|line| line.starts_with("minisign -S -s \"$SECRET_KEY\" -m \"$artifact\""))
        .expect("the script signs each artifact");
    let verifies = lines
        .iter()
        .position(|line| {
            line.starts_with("minisign -V -m \"$artifact\" -x \"$artifact.minisig\" -P \"$PUBKEY\"")
        })
        .expect("the script verifies the signature it wrote, with the published key");
    assert!(
        signs < verifies,
        "the verification runs before the signature it checks is written"
    );
    assert!(
        lines
            .get(verifies + 1)
            .is_some_and(|next| next.starts_with("die ") && next.contains("Refusing to publish")),
        "a signature that does not verify is not what stops the release"
    );
}

#[test]
fn the_secret_key_is_never_read_from_the_repository() {
    let script = read("ops/sign-release.sh");
    assert!(script.contains("RESOLUTE_SECRET_KEY"));
    assert!(script.contains("$HOME/.minisign/resolute.key"));
    assert!(!script.contains("$SANDBOX/resolute.key"));
}

#[test]
fn key_material_is_gitignored() {
    let ignore = std::fs::read_to_string(repo_root().join(".gitignore")).unwrap();
    assert!(ignore.contains("*.key"));
    assert!(ignore.contains("*.pem"));
}

#[test]
fn no_key_material_is_committed() {
    let out = Command::new("git")
        .args(["ls-files"])
        .current_dir(repo_root())
        .output()
        .expect("git should run");
    assert!(
        out.status.success(),
        "`git ls-files` refused, so nothing here says what is tracked: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let tracked = String::from_utf8_lossy(&out.stdout);
    assert!(
        tracked.lines().count() > 200,
        "`git ls-files` named {} files, so this is reading nothing and would \
         report no key material in a tree it never listed",
        tracked.lines().count()
    );
    for line in tracked.lines() {
        assert!(
            !line.ends_with(".key") && !line.ends_with(".pem"),
            "key material is tracked: {line}"
        );
    }
}

#[test]
fn the_published_installer_is_rendered_with_the_key_substituted() {
    let script = read("ops/sign-release.sh");
    assert!(script.contains("__FL_MINISIGN_PUBKEY__"));
    assert!(script.contains("dist/install.sh") || script.contains("$DIST/install.sh"));
    assert!(
        script.contains("placeholder survived substitution"),
        "the script should refuse to publish an unrendered installer"
    );
}

#[test]
fn the_installer_still_carries_the_placeholder_in_the_repository() {
    assert!(read("install/install.sh").contains("__FL_MINISIGN_PUBKEY__"));
}

#[test]
fn a_pinned_build_image_exists() {
    let dockerfile = read("Dockerfile");
    assert!(dockerfile.contains("FROM rust:"));
    assert!(
        !dockerfile.contains("FROM rust:latest"),
        "an unpinned image narrows nothing"
    );
    assert!(dockerfile.contains("x86_64-unknown-linux-musl"));
}

#[test]
fn the_pinned_image_can_actually_build_this_crate() {
    let dockerfile = read("Dockerfile");
    let tag = dockerfile
        .lines()
        .find_map(|l| l.strip_prefix("FROM rust:"))
        .expect("there should be a FROM rust: line");
    let major_minor = tag.split('-').next().unwrap();
    let (major, minor) = major_minor.split_once('.').expect("a x.y version tag");
    let (major, minor): (u32, u32) = (major.parse().unwrap(), minor.parse().unwrap());

    let manifest = read("Cargo.toml");
    let required = manifest
        .lines()
        .find_map(|l| l.strip_prefix("rust-version = "))
        .expect("Cargo.toml should state rust-version")
        .trim_matches('"')
        .to_string();
    let (req_major, req_minor) = required.split_once('.').unwrap();
    let (req_major, req_minor): (u32, u32) =
        (req_major.parse().unwrap(), req_minor.parse().unwrap());

    assert!(
        (major, minor) >= (req_major, req_minor),
        "the image pins Rust {major}.{minor} but the crate needs {required}"
    );
}

#[test]
fn the_lockfile_is_committed_and_the_build_is_locked() {
    assert!(repo_root().join("Cargo.lock").exists());

    let out = Command::new("git")
        .args(["ls-files", "Cargo.lock"])
        .current_dir(repo_root())
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "Cargo.lock",
        "Cargo.lock must be tracked at the workspace root, not ignored"
    );

    assert!(read("ops/build-release.sh").contains("--locked"));
    assert!(read("Dockerfile").contains("--locked"));
}

#[test]
fn the_release_profile_is_in_the_manifest_cargo_actually_reads() {
    let declares_profile = |manifest: &str| {
        manifest
            .lines()
            .any(|line| line.trim() == "[profile.release]")
    };

    let workspace = std::fs::read_to_string(repo_root().join("Cargo.toml"))
        .expect("the workspace root manifest should be readable");
    assert!(
        declares_profile(&workspace),
        "the release profile must live in the workspace root manifest"
    );
    for setting in [
        "opt-level = 3",
        "lto = true",
        "codegen-units = 1",
        r#"panic = "abort""#,
        "strip = true",
    ] {
        assert!(
            workspace.contains(setting),
            "the release profile lost `{setting}`"
        );
    }

    assert!(
        !declares_profile(&read("Cargo.toml")),
        "the crate manifest carries a `[profile.release]` cargo will ignore — \
         it belongs in the workspace root, and a copy here is a lie"
    );
}

#[test]
fn the_docs_state_plainly_that_builds_are_not_reproducible() {
    for doc in ["docs/releasing.md", "docs/install.md"] {
        let body = unwrapped(&read(doc));
        assert!(
            body.contains("Rust binaries are not guaranteed reproducible"),
            "{doc} should carry the honest statement"
        );
        assert!(
            body.contains("Authenticate a release with its minisign signature")
                && body.contains("A checksum from the download location alone does not authenticate a release"),
            "{doc} should name the actual trust mechanism, the signature, and say a checksum alone does not authenticate"
        );
    }
}

fn unwrapped(body: &str) -> String {
    body.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn the_docs_do_not_claim_reproducibility_as_a_goal() {
    for doc in ["docs/releasing.md", "docs/install.md"] {
        let body = read(doc).to_lowercase();
        for claim in [
            "reproducible builds as a goal",
            "byte-identical builds",
            "reproducible build guarantee",
        ] {
            assert!(!body.contains(claim), "{doc} should not claim '{claim}'");
        }
    }
}

#[test]
fn the_release_checklist_covers_the_steps_that_can_be_skipped_by_accident() {
    let doc = read("docs/releasing.md");
    for item in ["VERSION", "guardrails", "clippy", "signed", "placeholder"] {
        assert!(doc.contains(item), "the checklist should mention {item}");
    }
}

fn toolchain_check_with_rustc(answer: &str, image: &str) -> std::process::Output {
    let stubs = resolute::storage::scratch::root().join(format!(
        "pinned-toolchain-{}-{}",
        std::process::id(),
        answer.replace([' ', '.', '(', ')'], "_")
    ));
    let _ = std::fs::remove_dir_all(&stubs);
    std::fs::create_dir_all(&stubs).unwrap();
    let rustc = stubs.join("rustc");
    std::fs::write(&rustc, format!("#!/bin/sh\necho '{answer}'\n")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&rustc, std::fs::Permissions::from_mode(0o755)).unwrap();
    let dockerfile = stubs.join("Dockerfile");
    std::fs::write(&dockerfile, image).unwrap();
    let out = Command::new("sh")
        .arg("-c")
        .arg(
            "say() { printf '%s\\n' \"$*\"; }; die() { printf 'error: %s\\n' \"$*\" >&2; exit 1; }; \
             . \"$1\"; assert_pinned_toolchain \"$2\"",
        )
        .arg("sh")
        .arg(crate_root().join("packaging/toolchain.sh"))
        .arg(&dockerfile)
        .env("PATH", format!("{}:/usr/bin:/bin", stubs.display()))
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&stubs);
    out
}

#[test]
fn a_release_is_built_with_the_rust_the_image_pins() {
    let image = read("Dockerfile");
    let pinned = image
        .lines()
        .find_map(|l| l.strip_prefix("FROM rust:"))
        .and_then(|tag| tag.split('-').next())
        .expect("the Dockerfile pins a rust image")
        .to_string();
    let (major, minor) = pinned.split_once('.').expect("a x.y version tag");
    let other = format!("{major}.{}", minor.parse::<u32>().unwrap() + 1);

    let matching = toolchain_check_with_rustc(&format!("rustc {pinned}.3 (abc)"), &image);
    assert!(
        matching.status.success(),
        "the pinned version was refused: {}",
        String::from_utf8_lossy(&matching.stderr)
    );
    assert!(String::from_utf8_lossy(&matching.stdout).contains(&format!("Rust {pinned}")));

    let drifted = toolchain_check_with_rustc(&format!("rustc {other}.0 (abc)"), &image);
    let said = String::from_utf8_lossy(&drifted.stderr);
    assert!(!drifted.status.success(), "Rust {other} was accepted against a pin of {pinned}");
    assert!(said.contains(&other) && said.contains(&pinned), "{said}");

    let silent = toolchain_check_with_rustc("", &image);
    assert!(!silent.status.success(), "a rustc that answered nothing was accepted");

    let unpinned = toolchain_check_with_rustc(&format!("rustc {pinned}.0 (abc)"), "FROM rust:latest\n");
    assert!(!unpinned.status.success(), "an image that pins no version was accepted");
}

#[test]
fn the_release_script_checks_the_toolchain_before_it_builds() {
    let script = read("ops/build-release.sh");
    let sourced = script
        .find(". \"$CRATE/packaging/toolchain.sh\"")
        .expect("build-release.sh sources the toolchain check");
    let checked = script
        .find("assert_pinned_toolchain \"$CRATE/Dockerfile\"")
        .expect("build-release.sh checks the host's Rust against the Dockerfile");
    let first_build = script
        .find("cargo build")
        .expect("build-release.sh builds with cargo");
    let dashboard = script
        .find("build-dashboard.sh\"")
        .expect("build-release.sh builds the dashboard");
    assert!(sourced < checked && checked < first_build && checked < dashboard);
}
