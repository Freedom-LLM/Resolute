use std::path::{Path, PathBuf};
use std::process::Command;

fn crate_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}

fn named_by_the_shell(version: &str, target: &str) -> Option<String> {
    let script = crate_root().join("packaging/artifact.sh");
    let out = Command::new("sh")
        .arg("-c")
        .arg(format!(
            ". {} && artifact_name {version} {target}",
            script.display()
        ))
        .output()
        .expect("the shell ran");
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|name| !name.is_empty())
}

#[test]
fn every_script_and_document_names_the_artifact_the_build_emits() {
    let root = crate_root();
    let mut files: Vec<PathBuf> = Vec::new();
    for dir in ["ops", "packaging", "docs"] {
        let listing = std::fs::read_dir(root.join(dir))
            .unwrap_or_else(|err| panic!("{dir} cannot be listed: {err}"));
        for entry in listing {
            let path = entry.expect("an entry").path();
            if path.extension().is_some_and(|e| e == "sh" || e == "md") {
                files.push(path);
            }
        }
    }
    for dir in ["install"] {
        let listing = std::fs::read_dir(root.join(dir))
            .unwrap_or_else(|err| panic!("{dir} cannot be listed: {err}"));
        for entry in listing {
            let path = entry.expect("an entry").path();
            if path.extension().is_some_and(|e| e == "sh" || e == "md") {
                files.push(path);
            }
        }
    }
    files.retain(|path| path.is_file());
    assert!(
        files.len() > 8,
        "the walk came to {} scripts and documents, so it is reading nothing",
        files.len()
    );
    assert!(
        files.iter().any(|p| p.ends_with("install/install.sh")),
        "the script an operator runs to install is not among the files read, so \
         the name it downloads by is not checked at all"
    );

    let mut offenders: Vec<String> = Vec::new();
    for path in &files {
        let text = std::fs::read_to_string(path)
            .unwrap_or_else(|err| panic!("{} cannot be read: {err}", path.display()));
        for (number, line) in text.lines().enumerate() {
            if line.contains("resolute-")
                && !line.contains("resolute-v")
                && (line.contains("linux-musl") || line.contains("linux-gnu"))
            {
                offenders.push(format!(
                    "{}:{}: {}",
                    path.strip_prefix(&root).unwrap_or(path).display(),
                    number + 1,
                    line.trim()
                ));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "these name an artifact without the `v` the build puts before the \
         version, so a script looks for a file that is not there and an operator \
         verifies one that was never downloaded:\n  {}",
        offenders.join("\n  ")
    );
}

#[test]
fn the_name_the_shell_gives_is_the_name_for_every_way_an_architecture_is_written() {
    for (target, expected) in [
        ("x86_64-unknown-linux-musl", "resolute-v1.2.3-x86_64-linux-musl"),
        ("x86_64", "resolute-v1.2.3-x86_64-linux-musl"),
        ("amd64", "resolute-v1.2.3-x86_64-linux-musl"),
        ("aarch64-unknown-linux-musl", "resolute-v1.2.3-aarch64-linux-musl"),
        ("aarch64", "resolute-v1.2.3-aarch64-linux-musl"),
        ("arm64", "resolute-v1.2.3-aarch64-linux-musl"),
    ] {
        assert_eq!(
            named_by_the_shell("1.2.3", target).as_deref(),
            Some(expected),
            "`{target}` does not reach the name the build emits, so the script \
             that asks for it by that spelling looks for a file that is not there"
        );
    }
    assert_eq!(
        named_by_the_shell("1.2.3", "sparc"),
        None,
        "an architecture nothing is built for was given a name anyway"
    );
}
