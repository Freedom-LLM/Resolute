use crate::cli::Exit;
use crate::security::signing::{self, PublicKey, Verification};

use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Plain,
    Verify,
    BuildInfo,
}

pub fn parse(args: &[&str]) -> Result<Mode, String> {
    match args {
        [] => Ok(Mode::Plain),
        ["--verify"] => Ok(Mode::Verify),
        ["--build-info"] => Ok(Mode::BuildInfo),
        _ => Err("usage: resolute version [--verify | --build-info]".into()),
    }
}

pub fn signature_path_for(exe: &Path) -> PathBuf {
    match exe.to_str() {
        Some(text) => PathBuf::from(signing::signature_path(text)),
        None => {
            let mut name = exe.as_os_str().to_os_string();
            name.push(signing::SIGNATURE_SUFFIX);
            PathBuf::from(name)
        }
    }
}

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub fn verify_binary_saying_why(key: &PublicKey, exe: &Path, signature: &Path) -> (Verification, Option<String>) {
    if *key == PublicKey::Absent {
        return (Verification::NoEmbeddedKey, None);
    }
    let signature_text = match std::fs::read_to_string(signature) {
        Ok(text) => Some(text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => {
            return (
                Verification::UnreadableSignature,
                Some(format!("Reading {} failed: {err}.", signature.display())),
            );
        }
    };

    let Some(signature_text) = signature_text else { return (Verification::MissingSignature, None); };
    let verified = std::fs::read(exe).map_err(|why| format!("Reading {} failed: {why}.", exe.display())).and_then(|bytes| signing::verified_key(key, &signature_text, &bytes));
    match verified {
        Ok(key) => (Verification::Verified, Some(format!("Signing key: {key}"))),
        Err(why) => (Verification::Failed, Some(why)),
    }
}

pub fn signed_by(key_text: &str, sig_text: &str, bytes: &[u8]) -> bool {
    signing::verified_key(&PublicKey::Embedded(key_text.to_string()), sig_text, bytes).is_ok()
}

pub fn run(args: &[&str]) -> ExitCode {
    let json = args.contains(&"--json");
    let args: Vec<&str> = args.iter().copied().filter(|arg| *arg != "--json").collect();
    let mode = match parse(&args) {
        Ok(mode) => mode,
        Err(message) => {
            eprintln!("{message}");
            return Exit::General.into();
        }
    };

    match mode {
        Mode::Plain if json => {
            println!("{}", serde_json::json!({ "version": version() }));
            Exit::Success.into()
        }
        Mode::Plain => {
            println!("resolute {}", version());
            Exit::Success.into()
        }
        Mode::Verify => {
            let exe = match std::env::current_exe() {
                Ok(path) => path,
                Err(err) => {
                    eprintln!("Cannot locate the running binary to verify it: {err}");
                    return Exit::General.into();
                }
            };
            let signature = signature_path_for(&exe);
            let (result, why) = verify_binary_saying_why(&signing::embedded_key(), &exe, &signature);
            let message = match &why {
                Some(why) => format!("{} {why}", result.message()),
                None => result.message().to_string(),
            };
            if json {
                println!(
                    "{}",
                    serde_json::json!({
                        "version": version(),
                        "binary": exe.display().to_string(),
                        "signature": signature.display().to_string(),
                        "verified": result == Verification::Verified,
                        "message": message,
                    })
                );
                return result.exit().into();
            }

            println!("resolute {}", version());
            println!("binary:    {}", exe.display());
            println!("signature: {}", signature.display());
            println!("{message}");
            result.exit().into()
        }
        Mode::BuildInfo if json => {
            let info = build_info();
            println!(
                "{}",
                serde_json::json!({
                    "version": version(),
                    "target": info.target,
                    "rust_version": info.rust_version,
                    "lockfile_hash": info.lockfile_hash,
                    "build_env_hash": info.build_env_hash,
                })
            );
            Exit::Success.into()
        }
        Mode::BuildInfo => {
            println!("resolute {}", version());
            println!("{}", build_info().render());
            Exit::Success.into()
        }
    }
}

pub fn build_info() -> signing::Reproducibility {
    let target = option_env!("RESOLUTE_BUILD_TARGET").unwrap_or("unknown");
    let rust_version = option_env!("RESOLUTE_BUILD_RUSTC").unwrap_or("unknown");
    let lockfile_hash = option_env!("RESOLUTE_LOCKFILE_SHA256").unwrap_or("unknown");

    signing::Reproducibility {
        build_env_hash: signing::build_env_hash(&[
            ("target", target),
            ("rustc", rust_version),
            ("cargo.lock", lockfile_hash),
            ("version", version()),
        ]),
        target: target.to_string(),
        rust_version: rust_version.to_string(),
        lockfile_hash: lockfile_hash.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_declared_flags_are_the_only_ones_accepted() {
        assert_eq!(parse(&[]), Ok(Mode::Plain));
        assert_eq!(parse(&["--verify"]), Ok(Mode::Verify));
        assert_eq!(parse(&["--build-info"]), Ok(Mode::BuildInfo));
    }

    #[test]
    fn a_mistyped_flag_is_an_error_not_a_silent_version_print() {
        for bad in [
            vec!["--varify"],
            vec!["--verify", "extra"],
            vec!["-v"],
            vec!["--verify", "--build-info"],
        ] {
            assert!(parse(&bad).is_err(), "{bad:?} was accepted");
        }
    }

    #[test]
    fn the_signature_sits_beside_the_binary() {
        assert_eq!(
            signature_path_for(Path::new("/usr/local/bin/resolute")),
            PathBuf::from("/usr/local/bin/resolute.minisig")
        );
    }

    #[test]
    fn a_build_with_no_embedded_key_cannot_verify_itself() {
        let dir = tmpdir("nokey");
        let exe = dir.join("resolute");
        std::fs::write(&exe, b"binary").unwrap();
        let result = verify_binary_saying_why(&PublicKey::Absent, &exe, &signature_path_for(&exe)).0;
        assert_eq!(result, Verification::NoEmbeddedKey);
        assert!(!result.is_trustworthy());
        assert_eq!(result.exit(), Exit::General);
    }

    #[test]
    fn a_missing_signature_file_is_not_a_pass() {
        let dir = tmpdir("nosig");
        let exe = dir.join("resolute");
        std::fs::write(&exe, b"binary").unwrap();
        let key = PublicKey::Embedded(REAL_PUBKEY.into());
        let result = verify_binary_saying_why(&key, &exe, &signature_path_for(&exe)).0;
        assert_eq!(result, Verification::MissingSignature);
        assert!(!result.is_trustworthy());
    }

    #[test]
    fn a_signature_over_different_content_fails() {
        let dir = tmpdir("tampered");
        let exe = dir.join("resolute");
        std::fs::write(&exe, b"this is NOT the signed content").unwrap();
        let sig = signature_path_for(&exe);
        std::fs::write(&sig, REAL_SIGNATURE).unwrap();

        let key = PublicKey::Embedded(REAL_PUBKEY.into());
        let result = verify_binary_saying_why(&key, &exe, &sig).0;
        assert_eq!(result, Verification::Failed);
        assert!(!result.is_trustworthy());
        assert_eq!(result.message(), signing::FAILED_MESSAGE);
    }

    #[test]
    fn a_real_signature_over_the_real_content_verifies() {
        let dir = tmpdir("good");
        let exe = dir.join("resolute");
        std::fs::write(&exe, SIGNED_CONTENT).unwrap();
        let sig = signature_path_for(&exe);
        std::fs::write(&sig, REAL_SIGNATURE).unwrap();

        let key = PublicKey::Embedded(REAL_PUBKEY.into());
        let result = verify_binary_saying_why(&key, &exe, &sig).0;
        assert_eq!(
            result,
            Verification::Verified,
            "a good signature was rejected"
        );
        assert!(result.is_trustworthy());
        assert_eq!(result.exit(), Exit::Success);
    }

    #[test]
    fn a_signature_from_a_different_key_fails() {
        let dir = tmpdir("wrongkey");
        let exe = dir.join("resolute");
        std::fs::write(&exe, SIGNED_CONTENT).unwrap();
        let sig = signature_path_for(&exe);
        std::fs::write(&sig, REAL_SIGNATURE).unwrap();

        let key = PublicKey::Embedded(OTHER_PUBKEY.into());
        let result = verify_binary_saying_why(&key, &exe, &sig).0;
        assert_eq!(result, Verification::Failed);
    }

    #[test]
    fn build_info_reports_facts_and_claims_no_reproducibility() {
        let rendered = build_info().render();
        assert!(rendered.contains("goal, not a guarantee"));
        assert!(!rendered.contains("This binary is reproducible"));
        assert!(rendered.contains("build env hash:"));
    }

    fn tmpdir(tag: &str) -> PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-version-{tag}-{:?}-{}",
            std::thread::current().id(),
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    const REAL_PUBKEY: &str = include_str!("../../tests/fixtures/signing/test.pub.b64");
    const REAL_SIGNATURE: &str = include_str!("../../tests/fixtures/signing/signed.minisig");
    const SIGNED_CONTENT: &[u8] = include_bytes!("../../tests/fixtures/signing/signed.bin");
    const OTHER_PUBKEY: &str = include_str!("../../tests/fixtures/signing/other.pub.b64");
}
