#![allow(dead_code)]

use std::process::Command;

pub fn repository() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("the crate lives at <repo>/crates/resolute")
        .to_path_buf()
}

fn git(args: &[&str], why: &str) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(repository())
        .output()
        .unwrap_or_else(|err| panic!("`git {}` could not be run: {err}. {why}", args.join(" ")));
    assert!(
        out.status.success(),
        "`git {}` failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

pub static SHIPPING_DIRECTORIES: &[&str] = &["crates/", "packaging/", "ops/"];

pub fn paths() -> Vec<String> {
    let tracked = git(
        &["ls-files", "-z"],
        "What publishes is what git tracks, so without it this gate has no subject.",
    );
    let mut out: Vec<String> = tracked
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect();
    assert!(
        out.len() >= 400,
        "git reports {} tracked files, which cannot be this repository",
        out.len()
    );
    out.extend(arriving());
    out.sort();
    out.dedup();
    out
}

pub fn arriving() -> Vec<String> {
    let status = git(
        &["status", "--porcelain", "-z", "--untracked-files=all"],
        "A file that has not been tracked yet publishes on its first commit like any other.",
    );
    arriving_in(&status)
}

pub fn arriving_in(status: &str) -> Vec<String> {
    let mut arriving = Vec::new();
    let mut fields = status.split('\0');
    while let Some(entry) = fields.next() {
        let Some((code, path)) = entry.split_at_checked(3) else {
            continue;
        };
        if code.contains(['R', 'C']) {
            fields.next();
        }
        if !path.is_empty() && !code.starts_with("D ") && SHIPPING_DIRECTORIES.iter().any(|dir| path.starts_with(dir)) {
            arriving.push(path.to_string());
        }
    }
    arriving
}

pub fn paths_ending_in(suffixes: &[&str]) -> Vec<String> {
    paths()
        .into_iter()
        .filter(|path| suffixes.iter().any(|suffix| path.ends_with(suffix)))
        .collect()
}
