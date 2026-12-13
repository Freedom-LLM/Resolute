use resolute::security::egress::Allowlist;
use resolute::storage::Layout;
use resolute::storage::perms::Policy;
use serde_json::json;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-snapshot-ancestor-symlink-{}-{}",
            std::process::id(),
            resolute::session::live::new_id()
        ));
        std::fs::create_dir_all(&root).expect("create fixture root");
        Self { root }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn restore_refuses_a_symlink_that_replaced_a_captured_directory() {
    let fixture = Fixture::new();
    let home = fixture.root.join("home");
    let project = fixture.root.join("project");
    let outside = fixture.root.join("outside");
    let nested = project.join("dir");
    std::fs::create_dir_all(home.join("sessions/session")).expect("create session directory");
    std::fs::create_dir_all(&nested).expect("create captured directory");
    std::fs::create_dir_all(&outside).expect("create outside directory");
    std::fs::write(nested.join("file.txt"), "captured").expect("write captured file");
    std::fs::write(outside.join("file.txt"), "outside").expect("write outside file");

    let layout = Layout::at(&home);
    let capture = json!({"action": "capture", "name": "before", "scope": "files"});
    resolute::tools::snapshot::run(
        &layout,
        "session",
        Policy::default(),
        capture.as_object().expect("capture arguments"),
        &project,
        Default::default(),
        &Allowlist::default(),
    )
    .expect("capture snapshot");

    std::fs::remove_dir_all(&nested).expect("remove captured directory");
    symlink(&outside, &nested).expect("replace directory with symlink");
    let restore = json!({"action": "restore", "name": "before"});
    let refusal = resolute::tools::snapshot::run(
        &layout,
        "session",
        Policy::default(),
        restore.as_object().expect("restore arguments"),
        &project,
        Default::default(),
        &Allowlist::default(),
    )
    .expect_err("restore through a linked ancestor must be refused")
    .to_string();

    assert!(
        refusal.contains("symbolic link") && refusal.contains("Remove the link"),
        "the refusal must identify the risk and tell the operator how to fix it: {refusal}"
    );
    assert_eq!(
        std::fs::read_to_string(outside.join("file.txt")).expect("read outside file"),
        "outside",
        "snapshot restore escaped through a linked ancestor"
    );
}
