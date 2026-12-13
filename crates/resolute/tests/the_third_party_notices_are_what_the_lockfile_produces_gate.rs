#[path = "common/enforcement.rs"]
mod enforcement;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

#[test]
fn the_shipped_third_party_notices_are_the_ones_the_dependency_tree_produces() {
    let root = repository_root();
    let script = root.join("ops/gen_third_party_licenses.py");
    assert!(script.is_file(), "{} is not there", script.display());
    let cargo = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|home| home.join(".cargo/bin/cargo"))
        .filter(|path| path.is_file());
    let Some(cargo) = cargo else {
        enforcement::may_stand_down(
            enforcement::REQUIRE_NOTICES,
            "the third-party notices against the dependency tree",
            "the generator reads cargo from ~/.cargo/bin/cargo and this account has none there",
            "this gate on an account with a rustup cargo under its home",
        );
        return;
    };
    let output = Command::new("timeout")
        .args(["--kill-after=5", "240", "python3"])
        .arg(&script)
        .arg("--check")
        .current_dir(&root)
        .stdin(Stdio::null())
        .output()
        .expect("python3 runs the generator");
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    println!("checked with {}:\n{said}", cargo.display());
    assert!(
        output.status.success(),
        "crates/resolute/THIRD-PARTY-LICENSES is not what ops/gen_third_party_licenses.py produces from Cargo.lock, \
         so the packages ship notices for a dependency tree this build does not have:\n{said}"
    );
}
