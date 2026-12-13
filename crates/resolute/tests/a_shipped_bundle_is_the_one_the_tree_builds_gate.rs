#[path = "common/reads.rs"]
mod reads;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in reads::absent_or_list(&dir) {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path.strip_prefix(root).expect("under the root").to_path_buf());
            }
        }
    }
    out.sort();
    out
}

fn differences(fresh: &Path, shipped: &Path) -> Vec<String> {
    let built = files_under(fresh);
    let held = files_under(shipped);
    let mut out = Vec::new();
    for rel in &built {
        let theirs = shipped.join(rel);
        if !theirs.is_file() {
            out.push(format!("{} is built and not shipped", rel.display()));
            continue;
        }
        let a = std::fs::read(fresh.join(rel)).expect("a built file");
        let b = std::fs::read(&theirs).expect("a shipped file");
        if a != b {
            out.push(format!("{} differs ({} built bytes, {} shipped)", rel.display(), a.len(), b.len()));
        }
    }
    for rel in &held {
        if !fresh.join(rel).is_file() {
            out.push(format!("{} is shipped and not built", rel.display()));
        }
    }
    out
}

fn fresh_build() -> PathBuf {
    let root = repository_root();
    let vite = root.join("dashboard/node_modules/.bin/vite");
    assert!(
        vite.is_file(),
        "{} is not there, and the bundle can only be compared with what the tree builds by building it. \
         crates/resolute/ops/build-dashboard.sh installs what the page needs.",
        vite.display()
    );
    let out = resolute::storage::scratch::root().join(format!("bundle-from-tree-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&out);
    let built = Command::new(&vite)
        .args(["build", "--outDir"])
        .arg(&out)
        .arg("--emptyOutDir")
        .current_dir(root.join("dashboard"))
        .stdin(Stdio::null())
        .output()
        .expect("vite runs");
    assert!(
        built.status.success(),
        "the tree's dashboard/src does not build, so nothing can say what bundle it produces:\n{}{}",
        String::from_utf8_lossy(&built.stdout),
        String::from_utf8_lossy(&built.stderr)
    );
    let count = files_under(&out).len();
    assert!(count >= 3, "the build produced {count} file(s), so the comparison would prove nothing");
    println!("built {count} files from dashboard/src in {}", out.display());
    out
}

#[test]
fn the_shipped_bundle_is_byte_for_byte_what_the_tree_builds() {
    let fresh = fresh_build();
    let shipped = repository_root().join("crates/resolute/assets/dashboard");
    let found = differences(&fresh, &shipped);
    let _ = std::fs::remove_dir_all(&fresh);
    assert!(
        found.is_empty(),
        "the embedded bundle is not what dashboard/src builds, so the binary serves a page \
         no committed source produces. Run crates/resolute/ops/build-dashboard.sh:\n  {}",
        found.join("\n  ")
    );
}

#[test]
fn control_the_comparison_sees_one_byte_and_one_missing_file() {
    let fresh = fresh_build();
    let copy = resolute::storage::scratch::root().join(format!("bundle-copy-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&copy);
    for rel in files_under(&fresh) {
        let to = copy.join(&rel);
        std::fs::create_dir_all(to.parent().expect("a parent")).expect("a directory");
        std::fs::copy(fresh.join(&rel), &to).expect("a copy");
    }
    assert!(differences(&fresh, &copy).is_empty(), "an exact copy reads as different");
    let mut bytes = std::fs::read(copy.join("assets/index.js")).expect("the script");
    bytes.push(b' ');
    std::fs::write(copy.join("assets/index.js"), bytes).expect("the planted byte");
    std::fs::remove_file(copy.join("index.html")).expect("the planted absence");
    let found = differences(&fresh, &copy);
    let _ = std::fs::remove_dir_all(&fresh);
    let _ = std::fs::remove_dir_all(&copy);
    assert!(
        found.iter().any(|f| f.starts_with("assets/index.js differs")) && found.iter().any(|f| f == "index.html is built and not shipped"),
        "the comparison did not see what was planted: {found:?}"
    );
}
