use resolute::security::egress::Allowlist;
use resolute::storage::{Layout, perms::Policy};
use serde_json::json;

#[test]
fn snapshot_capture_does_not_read_a_directory_reached_through_a_link() {
    let base = resolute::storage::scratch::root().join(format!(
        "resolute-snapshot-link-capture-{}-{}",
        std::process::id(),
        resolute::session::live::new_id()
    ));
    let project = base.join("project");
    let outside = base.join("outside");
    let state = base.join("state");
    std::fs::create_dir_all(&project).expect("create project");
    std::fs::create_dir_all(&outside).expect("create outside");
    std::fs::create_dir_all(state.join("sessions/session")).expect("create state");
    std::fs::write(outside.join("credential.txt"), "outside-secret").expect("write outside");
    std::os::unix::fs::symlink(&outside, project.join("linked")).expect("link outside");
    std::fs::write(project.join("kept.txt"), "inside").expect("write inside");

    let layout = Layout::at(&state);
    let args = json!({"action": "capture", "name": "before", "scope": "files"});
    let produced = resolute::tools::snapshot::run(
        &layout,
        "session",
        Policy::default(),
        args.as_object().expect("arguments"),
        &project,
        Default::default(),
        &Allowlist::default(),
    )
    .expect("capture snapshot");
    assert_eq!(
        produced.result["summary"]["files_captured"],
        json!(1),
        "Snapshot captured something other than the one file in the project: two means it \
         followed the link and read outside the project, none means it captures nothing at \
         all and refusing the link proves nothing"
    );

    std::fs::remove_dir_all(base).expect("remove fixture");
}
