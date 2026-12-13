#[path = "common/enforcement.rs"]
mod enforcement;
#[path = "common/reads.rs"]
mod reads;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root").to_path_buf()
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("a folder in the copy");
    for entry in reads::absent_or_list(from) {
        let name = entry.file_name();
        if name == "node_modules" || name == "dist" {
            continue;
        }
        let kind = entry.file_type().expect("a file type");
        if kind.is_dir() {
            copy_tree(&entry.path(), &to.join(&name));
        } else if kind.is_file() {
            std::fs::copy(entry.path(), to.join(&name)).expect("a file of the tree");
        }
    }
}

fn a_tree_to_build_in(tag: &str) -> Option<PathBuf> {
    let root = repository_root();
    if enforcement::free_bytes(&resolute::storage::scratch::root()) < 10_500_000_000 {
        enforcement::stood_down("the dashboard build permission rows", Some("scratch has less than 10.5 GB free"), "these rows after the operator frees scratch space");
        return None;
    }
    let modules = root.join("dashboard/node_modules");
    assert!(modules.join(".bin/vite").is_file(), "{} is not there, so the bundle cannot be built. crates/resolute/ops/build-dashboard.sh installs what the page needs.", modules.display());
    let copy = resolute::storage::scratch::root().join(format!("dashboard-build-{tag}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&copy);
    copy_tree(&root.join("dashboard"), &copy.join("dashboard"));
    std::os::unix::fs::symlink(&modules, copy.join("dashboard/node_modules")).expect("the page's modules in the copy");
    std::fs::create_dir_all(copy.join("crates/resolute/ops")).expect("an ops folder");
    std::fs::copy(root.join("crates/resolute/ops/build-dashboard.sh"), copy.join("crates/resolute/ops/build-dashboard.sh")).expect("the build script");
    copy_tree(&root.join("crates/resolute/assets/dashboard"), &copy.join("crates/resolute/assets/dashboard"));
    Some(copy)
}

fn build(copy: &Path, path: &str) -> (bool, String) {
    let out = Command::new("sh")
        .arg(copy.join("crates/resolute/ops/build-dashboard.sh"))
        .env("PATH", path)
        .stdin(Stdio::null())
        .output()
        .expect("the build script runs");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn a_bundle_whose_permissions_cannot_be_set_is_still_embedded_and_says_who_fixes_them() {
    let Some(copy) = a_tree_to_build_in("refused-chmod") else { return };
    let stand_in = copy.join("refusing-bin");
    std::fs::create_dir_all(&stand_in).expect("a folder for the stand-in");
    let chmod = stand_in.join("chmod");
    std::fs::write(&chmod, "#!/bin/sh\necho \"chmod: changing permissions of '$2': Operation not permitted\" >&2\nexit 1\n").expect("a refusing chmod");
    std::process::Command::new("/bin/chmod").arg("0755").arg(&chmod).status().expect("the stand-in made runnable");
    let path = format!("{}:{}", stand_in.display(), std::env::var("PATH").unwrap_or_default());
    let (ok, said) = build(&copy, &path);
    let _ = std::fs::remove_dir_all(&copy);
    assert!(ok && said.contains("Embedded bundle in"), "the build stopped when the bundle's permissions could not be set, and said nothing about why:\n{said}");
    assert!(said.contains("chmod -R g+w"), "the build went on without saying that the bundle's group write could not be set, or who sets it and how:\n{said}");
}

#[test]
fn control_a_build_that_can_set_permissions_says_nothing_about_them() {
    let Some(copy) = a_tree_to_build_in("plain") else { return };
    let (ok, said) = build(&copy, &std::env::var("PATH").unwrap_or_default());
    let mode = std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(copy.join("crates/resolute/assets/dashboard/index.html")).expect("the embedded page").permissions()) & 0o777;
    let _ = std::fs::remove_dir_all(&copy);
    assert!(ok && said.contains("Embedded bundle in"), "the control failed: a plain build of the copy did not finish:\n{said}");
    assert!(!said.contains("chmod -R g+w"), "a build that set every permission still says it could not:\n{said}");
    assert_eq!(mode, 0o664, "the control failed: the embedded page was not given group write, so the stand-in above proves nothing");
}
